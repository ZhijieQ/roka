use uuid::Uuid;

use crate::machines::Span;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    pub run: Uuid,
    pub name: String,
    pub span: Span,
    pub there: usize,
    pub beginning: usize,
    pub spare: usize,
    /// One more can be begun: it is installed, it fits, and it is not held back after it came to nothing.
    pub able: bool,
    pub failing: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Asked {
    pub on: bool,
    /// Off, one is closed only once it has had nothing to do for long enough.
    pub lingers: bool,
    pub due: bool,
    /// Work has waited for long enough while all were at it.
    pub piled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Begin,
    /// One that has had nothing to do.
    CloseSpare,
    /// Whatever it does: what it has in hand is finished.
    Close,
    Nothing,
}

pub(super) fn step(me: Uuid, all: &[Seen], asked: Asked) -> Step {
    let Some(mine) = all.iter().find(|one| one.run == me) else {
        return Step::Nothing;
    };
    if mine.there > mine.span.most {
        return Step::Close;
    }
    if !asked.on {
        return match (asked.lingers, mine.there, mine.spare) {
            (false, 1.., _) => Step::Close,
            (true, _, 1..) => Step::CloseSpare,
            _ => Step::Nothing,
        };
    }
    if mine.there < mine.span.least {
        return if mine.able {
            Step::Begin
        } else {
            Step::Nothing
        };
    }
    let there: usize = all.iter().map(|one| one.there).sum();
    let beginning = all.iter().any(|one| one.beginning > 0);
    if there == 0 || (asked.piled && !beginning) {
        let next = all
            .iter()
            .filter(|one| one.able && one.there < one.span.most)
            .min_by_key(|one| (one.failing, one.there, &one.name, one.run));
        return match next {
            Some(next) if next.run == me => Step::Begin,
            _ => Step::Nothing,
        };
    }
    if there > 1 && !asked.due {
        let next = all
            .iter()
            .filter(|one| one.spare > 0 && one.there > one.span.least)
            .max_by_key(|one| (one.there, &one.name, one.run));
        if next.is_some_and(|next| next.run == me) {
            return Step::CloseSpare;
        }
    }
    Step::Nothing
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(n: u128, there: usize, least: usize, most: usize) -> Seen {
        Seen {
            run: Uuid::from_u128(n),
            name: format!("m{n}"),
            span: Span { least, most },
            there,
            able: true,
            ..Seen::default()
        }
    }
    fn steps(all: &[Seen], asked: Asked) -> Vec<Step> {
        all.iter().map(|one| step(one.run, all, asked)).collect()
    }
    const ON: Asked = Asked {
        on: true,
        lingers: false,
        due: false,
        piled: false,
    };

    #[test]
    fn one_alone_begins_the_first_and_each_its_least() {
        let all = [seen(1, 0, 0, 2), seen(2, 0, 0, 2)];
        assert_eq!(steps(&all, ON), [Step::Begin, Step::Nothing]);
        let all = [seen(1, 1, 0, 2), seen(2, 0, 1, 2)];
        assert_eq!(steps(&all, ON), [Step::Nothing, Step::Begin]);
    }

    #[test]
    fn piled_up_work_brings_one_more_where_there_are_fewest_and_no_more_than_one() {
        let piled = Asked {
            due: true,
            piled: true,
            ..ON
        };
        let mut all = [seen(1, 2, 0, 3), seen(2, 1, 0, 3), seen(3, 0, 0, 0)];
        let next = [Step::Nothing, Step::Begin, Step::Nothing];
        assert_eq!(steps(&all, piled), next);
        all[1].able = false;
        assert_eq!(steps(&all, piled)[0], Step::Begin, "another takes it over");
        all[0].beginning = 1;
        assert_eq!(steps(&all, piled), [Step::Nothing; 3]);
        let full = [seen(1, 3, 0, 3)];
        assert_eq!(steps(&full, piled), [Step::Nothing]);
    }

    #[test]
    fn one_with_nothing_to_do_goes_at_a_time_and_the_last_stays_while_it_is_on() {
        let mut all = [seen(1, 1, 0, 3), seen(2, 2, 0, 3)];
        (all[0].spare, all[1].spare) = (1, 1);
        assert_eq!(steps(&all, ON), [Step::Nothing, Step::CloseSpare]);
        let due = Asked { due: true, ..ON };
        assert_eq!(steps(&all, due), [Step::Nothing; 2]);
        let mut last = [seen(1, 1, 0, 3)];
        last[0].spare = 1;
        assert_eq!(steps(&last, ON), [Step::Nothing]);
        let off = Asked {
            on: false,
            lingers: true,
            ..ON
        };
        assert_eq!(steps(&last, off), [Step::CloseSpare]);
        last[0].spare = 0;
        assert_eq!(steps(&last, off), [Step::Nothing]);
    }

    #[test]
    fn closed_by_a_person_or_with_none_to_be_there_all_go() {
        let all = [seen(1, 2, 1, 3), seen(2, 1, 0, 0)];
        let off = Asked { on: false, ..ON };
        assert_eq!(steps(&all, off), [Step::Close, Step::Close]);
        assert_eq!(steps(&all, ON), [Step::Nothing, Step::Close]);
    }
}
