//! Who is let in: the one place it is decided, for a route, a plain axum router and the tool of an assistant alike.

use axum::http::{HeaderMap, header};
use roka_core::{Access, Action, Caller, Origin, Refusal, Result, Way};

use crate::{Server, around};

/// What is asked of whoever comes.
pub(crate) struct Door<'a> {
    /// What is done behind it, and who may.
    pub action: &'a Action,
    /// It changes nothing.
    pub reads: bool,
    /// Open to who has not shown the second factor that is wanted.
    pub before_second_factor: bool,
    /// Also for who looks as another, though it is no read.
    pub while_looking: bool,
    /// For who he is himself, in whose seat ever he sits.
    pub as_himself: bool,
    /// Also for guests, who are let in nowhere else.
    pub for_guests: bool,
    /// He has to have shown lately that it is he.
    pub confirmed: bool,
    /// An assistant may come here: it is their door, or one of the tools it was given.
    pub assistants: bool,
    /// Done too while the system may only be looked at ([`roka_core::Bounds`]).
    pub always: bool,
    /// Only who holds the permission over everything comes in: what is behind it does not say over which data it is needed.
    pub everywhere: bool,
}

impl Door<'_> {
    /// Who comes with a request, if he is let in. `seen`: he is there now; an answer sent live by itself is no sign of him.
    pub(crate) async fn opens(
        &self,
        server: &Server,
        headers: &HeaderMap,
        origin: Origin,
        seen: bool,
    ) -> Result<Caller> {
        let caller = match server
            .caller(headers, origin.clone(), seen, self.as_himself)
            .await
        {
            // Whoever comes with a session that is over is nobody: what is for all is for him too. It counted already.
            Err(error)
                if self.action.access == roka_core::PUBLIC
                    && error.refusal().is_some_and(|no| no.status == 401)
                    && !headers.contains_key(header::AUTHORIZATION) =>
            {
                Caller::anonymous(origin)
            }
            Err(error) => return Err(error),
            Ok(caller) => {
                if seen {
                    server.limits.take(&caller)?;
                }
                self.stands_as(caller)
            }
        };
        self.same_site(server, headers, &caller)?;
        if caller.former && !self.only_looks(headers) {
            return Err(Refusal::not_signed_in().into());
        }
        // Who looks as another changes nothing in his name, and does not see what that one would have to show again that it is he for.
        let looks = caller.acting.is_some() && !caller.is_seated();
        if looks && !self.while_looking && (self.confirmed || !self.only_looks(headers)) {
            let error = Refusal::not_allowed("only_looking", "").into();
            let name = &self.action.name;
            server
                .cx
                .record_error(&caller, name, !self.reads, &error)
                .await;
            return Err(error);
        }
        let looks = self.only_looks(headers);
        self.lets_in(server, &caller, looks).await?;
        Ok(caller)
    }

    /// What is for all is for a guest as for anybody: as nobody, for he holds no more than they do.
    pub(crate) fn stands_as(&self, caller: Caller) -> Caller {
        if caller.guest && !self.for_guests && self.action.access == roka_core::PUBLIC {
            Caller::anonymous(caller.origin)
        } else {
            caller
        }
    }

    /// Whether somebody who is known already is let in: what is asked of a tool as well, which no request of his own goes to.
    /// `looks`: nothing is altered by it.
    pub(crate) async fn lets_in(
        &self,
        server: &Server,
        caller: &Caller,
        looks: bool,
    ) -> Result<()> {
        // An assistant reaches only the tools it was given, through the door for it (MCP).
        if caller.way == Way::Assistant && !self.assistants {
            return Err(Refusal::not_allowed("assistants_use_tools", "").into());
        }
        let guest = caller.guest && !self.for_guests && self.action.access != roka_core::PUBLIC;
        let may = if guest {
            Err(Refusal::not_allowed("guests_not_here", "").into())
        } else {
            self.may(caller)
        };
        if let Err(error) = may {
            if !self.action.tried {
                server
                    .cx
                    .record_error(caller, &self.action.name, !self.reads, &error)
                    .await;
            }
            return Err(error);
        }
        let module = self.action.name.split('.').next().unwrap_or_default();
        let within = server.cx.within_for(caller).await?;
        within.lets(module, looks || self.always)?;
        if caller.second_factor_missing && !self.before_second_factor {
            return Err(Refusal::new(403, "second_factor_missing").passing().into());
        }
        if self.confirmed {
            caller.confirmed_lately(server.cx.now())?;
        }
        Ok(())
    }

    fn may(&self, caller: &Caller) -> Result<()> {
        match self.action.access {
            Access::Public => Ok(()),
            Access::SignedIn => caller.account().map(drop),
            Access::Needs(permission) => {
                caller.account()?;
                let held = caller.has(permission);
                if held && (!self.everywhere || caller.reach(permission).everything) {
                    return Ok(());
                }
                let why = if held {
                    "out_of_scope"
                } else {
                    "no_permission"
                };
                Err(Refusal::not_allowed(why, permission.name).into())
            }
        }
    }

    /// A connection that goes on as another (a WebSocket) is asked for by a GET, and then says whatever it likes.
    fn only_looks(&self, headers: &HeaderMap) -> bool {
        self.reads && !headers.contains_key(header::UPGRADE)
    }

    /// Refuses a write a cookie lets in that comes from another site's page. A device or a program shows its token, which no
    /// other site makes it send; a listed site asks with a token, or as nobody (to sign in on a device).
    fn same_site(&self, server: &Server, headers: &HeaderMap, caller: &Caller) -> Result<()> {
        let listed = caller.session.is_none() && server.lists(headers);
        if self.only_looks(headers) || caller.bearer || listed {
            return Ok(());
        }
        around::same_site(headers)
    }
}
