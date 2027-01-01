use super::*;

const LIVE: Cases = Cases::from_bits(0b1111);
const ACTIONS: [&str; 4] = ["keep", "change", "keep", "change"];
const NUISANCE: [Cases; 2] = [Cases::from_bits(0b0011), Cases::from_bits(0b1100)];
const DECISIVE: [Cases; 2] = [Cases::from_bits(0b0101), Cases::from_bits(0b1010)];
const SOMETIMES: [Cases; 2] = [Cases::from_bits(0b0101), LIVE];

fn offer<'a>(
    scope: &'a u32,
    key: &'static str,
    cost: u32,
    answers: &'a [Cases],
) -> Offer<'a, u32, &'static str> {
    Offer {
        scope,
        key,
        cost,
        answers,
    }
}

#[test]
fn saves_the_budget_for_an_action_distinction() {
    let scope = 0;
    let offers = [
        offer(&scope, "low cost, different cases", 1, &NUISANCE),
        offer(&scope, "action", 2, &DECISIVE),
    ];
    assert_eq!(
        select(&scope, LIVE, &ACTIONS, &offers, 2),
        Ok(Next::Ask {
            key: &"action",
            cost: 2
        })
    );
    let reply = Reply {
        scope: &scope,
        key: &"action",
        answer: 1,
    };
    let after = offers[1].refine(&scope, LIVE, reply).unwrap();
    assert_eq!(
        select(&scope, after, &ACTIONS, &offers, 0),
        Ok(Next::Settled(&"change"))
    );
}

#[test]
fn guaranteed_progress_wins_when_affordable_but_partial_evidence_can_help() {
    let scope = 0;
    let offers = [
        offer(&scope, "partial", 1, &SOMETIMES),
        offer(&scope, "guaranteed", 2, &DECISIVE),
    ];
    assert_eq!(
        select(&scope, LIVE, &ACTIONS, &offers, 2),
        Ok(Next::Ask {
            key: &"guaranteed",
            cost: 2
        })
    );
    assert_eq!(
        select(&scope, LIVE, &ACTIONS, &offers, 1),
        Ok(Next::Ask {
            key: &"partial",
            cost: 1
        })
    );
    assert_eq!(
        select(&scope, LIVE, &ACTIONS, &offers, 0),
        Ok(Next::Unaffordable {
            cost: 1,
            distinction: Distinction { left: 0, right: 1 }
        })
    );
}

#[test]
fn incomplete_and_stale_menus_leave_the_actual_question_open() {
    let current = 1;
    let retired = 0;
    let offers = [
        offer(&current, "partial map", 0, &DECISIVE[..1]),
        offer(&retired, "stale", 0, &DECISIVE),
        offer(&current, "nuisance", 0, &NUISANCE),
    ];
    assert_eq!(
        select(&current, LIVE, &ACTIONS, &offers, 8),
        Ok(Next::Unresolved(Distinction { left: 0, right: 1 }))
    );
    assert_eq!(
        select(
            &current,
            Cases::from_bits(1 << ACTIONS.len()),
            &ACTIONS,
            &offers,
            8
        ),
        Err(Invalid::Cases)
    );
}

#[test]
fn late_answer_does_not_refine_new_scope_or_another_question() {
    let retired = 0;
    let current = 1;
    let question = offer(&current, "action", 1, &DECISIVE);
    let late = Reply {
        scope: &retired,
        key: &"action",
        answer: 1,
    };
    assert_eq!(question.refine(&current, LIVE, late), Err(Invalid::Stale));
    let other = Reply {
        scope: &current,
        key: &"other source",
        answer: 1,
    };
    assert_eq!(
        question.refine(&current, LIVE, other),
        Err(Invalid::WrongQuestion)
    );
    let incompatible = Reply {
        scope: &current,
        key: &"action",
        answer: 1,
    };
    assert_eq!(
        question.refine(&current, DECISIVE[0], incompatible),
        Err(Invalid::IncompatibleAnswer)
    );
    let unlisted = Reply {
        scope: &current,
        key: &"action",
        answer: DECISIVE.len(),
    };
    assert_eq!(
        question.refine(&current, LIVE, unlisted),
        Err(Invalid::UnlistedAnswer)
    );
}
