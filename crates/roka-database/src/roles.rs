use tokio_postgres::{Client, error::SqlState, types::ToSql};

use crate::{Doing, Error, Result, open};

/// Makes the logins and their database, as the addresses say, from `admin`, a login that may make roles and databases: the
/// one that owns the database, and the others, each with whether it reads everything and
/// makes databases (to try a backup out in). Where a name is given, the address has to be of it.
pub async fn make(
    admin: &str,
    (owner, named): (&str, Option<&str>),
    others: &[(&str, Option<&str>, bool)],
) -> Result<()> {
    let mut name = None;
    let mut passwords = Vec::new();
    let mut owner_role = String::new();
    let all = std::iter::once((owner, named, false)).chain(others.iter().copied());
    for (nth, (url, named, reads_all)) in all.enumerate() {
        let config = open::parse(url)?;
        let password = config
            .get_password()
            .and_then(|p| std::str::from_utf8(p).ok())
            .filter(|p| !p.is_empty());
        let role = config.get_user().filter(|u| named.is_none_or(|n| n == *u));
        let (Some(password), Some(role)) = (password, role) else {
            return Err(Error::Wrong(format!(
                "prepare: the address of {} has no password or another login",
                named.unwrap_or("a login")
            )));
        };
        if nth == 0 {
            owner_role = role.to_owned();
        } else if role == owner_role {
            // The same login runs the program as owns it: there is nothing to make for it.
            continue;
        }
        passwords.push((role.to_owned(), password.to_owned(), reads_all));
        let database = config.get_dbname().unwrap_or_default().to_owned();
        if database.is_empty() || name.as_ref().is_some_and(|n| *n != database) {
            return Err(Error::Wrong(
                "prepare: the addresses name no database, or different ones".to_owned(),
            ));
        }
        name = Some(database);
    }
    let name = name.unwrap_or_default();

    let db = open::single(admin).await?;
    crate::migrate::new_enough(&db).await?;
    let doing = || "prepare".to_owned();
    // Tests and the programs on a developer's machine share one server and prepare at once: they take turns. The lock
    // goes with the connection.
    db.execute("SELECT pg_advisory_lock($1)", &[&720_261_215_i64])
        .await
        .doing(doing)?;
    for (role, password, reads_all) in &passwords {
        // Where the database writes its statements down, it does not write the password down.
        let password = postgres_protocol::password::scram_sha_256(password.as_bytes());
        let there = db
            .query_opt("SELECT 1 FROM pg_roles WHERE rolname = $1", &[role])
            .await
            .doing(doing)?
            .is_some();
        let how = if there { "ALTER" } else { "CREATE" };
        let makes = if *reads_all { "CREATEDB" } else { "NOCREATEDB" };
        let build = format!(
            "SELECT format('{how} ROLE %I LOGIN NOSUPERUSER {makes} NOCREATEROLE PASSWORD %L', $1::text, $2::text)"
        );
        quoted(&db, &build, &[role, &password])
            .await
            .doing(|| format!("prepare {role}"))?;
        if *reads_all {
            quoted(
                &db,
                "SELECT format('GRANT pg_read_all_data TO %I', $1::text)",
                &[role],
            )
            .await
            .doing(|| format!("prepare {role}"))?;
        }
    }
    let there = db
        .query_opt("SELECT 1 FROM pg_database WHERE datname = $1", &[&name])
        .await
        .doing(doing)?
        .is_some();
    if !there {
        let made = quoted(
            &db,
            "SELECT format('CREATE DATABASE %I OWNER %I', $1::text, $2::text)",
            &[&name, &owner_role],
        )
        .await;
        match made {
            // Made by another program at the same moment.
            Err(e) if e.code() == Some(&SqlState::DUPLICATE_DATABASE) => {}
            made => made.doing(|| format!("prepare {name}"))?,
        }
    }
    let grants: [(&str, &[&(dyn ToSql + Sync)]); 2] = [
        (
            "SELECT format('ALTER DATABASE %I OWNER TO %I', $1::text, $2::text)",
            &[&name, &owner_role],
        ),
        (
            "SELECT format('REVOKE ALL ON DATABASE %I FROM PUBLIC', $1::text)",
            &[&name],
        ),
    ];
    for (build, words) in grants {
        quoted(&db, build, words)
            .await
            .doing(|| format!("prepare {name}"))?;
    }
    for (role, _, _) in passwords.iter().skip(1) {
        let build = "SELECT format('GRANT CONNECT ON DATABASE %I TO %I', $1::text, $2::text)";
        quoted(&db, build, &[&name, role])
            .await
            .doing(|| format!("prepare {name}"))?;
    }
    Ok(())
}

/// Builds a statement with the names and words quoted by the server, which then runs it: statements that make roles and
/// databases take no parameters.
async fn quoted(
    db: &Client,
    build: &str,
    words: &[&(dyn ToSql + Sync)],
) -> std::result::Result<(), tokio_postgres::Error> {
    let statement: String = db.query_one(build, words).await?.try_get(0)?;
    db.batch_execute(&statement).await
}
