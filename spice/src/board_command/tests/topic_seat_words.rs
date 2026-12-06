//! A preview shows the words each group on the seat is named from, and which
//! of them the previewed statement wrote itself.

use super::*;
use crate::board_command::topic_tree::TopicTree;
use wire::intent::TaskRoute;

/// Three subjects, four statements each.
const BOARD: [&str; 12] = [
    "Store the release signing key in the hardware vault",
    "Verify release signatures before the installer runs",
    "Publish the public half of the release signing key",
    "Record which signing key signed each release",
    "Migrate the orders table to the partitioned schema",
    "Backfill the partitioned orders schema from the old table",
    "Add a rollback step to the orders schema migration",
    "Run the orders migration in batches to limit table locks",
    "Let the dashboard switch between light and dark theme",
    "Persist the chosen dashboard theme per operator",
    "Fix contrast of chart labels in the dark dashboard theme",
    "Follow the system setting for the dashboard theme by default",
];

#[test]
fn a_preview_names_each_level_from_its_listed_words_and_marks_its_own() {
    let (root, bus, epoch, _) = fixture("topic-seat-words", 1);
    std::fs::write(
        root.join("spice.toml"),
        "[team.default]\ndrive=[{topic=['/**']}]\n",
    )
    .unwrap();
    for (i, title) in BOARD.into_iter().enumerate() {
        // Each pitch and term restates its title, so no shared fixture text
        // joins the subjects.
        issue_add(
            &bus,
            epoch,
            Actor::TEST_PRINCIPAL,
            &format!("seat-{i}"),
            wire::intent::TaskAdd {
                pitch: title.to_owned(),
                ..authored_add(title, "/board/test", Some("todo"), &[title])
            },
        );
    }
    let repository = Repository::discover(&*root).expect("fixture repository resolves");
    let tree = TopicTree::default();
    tree.update(&bus.task_snapshot().unwrap());
    let (title, pitch) = (
        "Rotate the signing key in the hardware vaults",
        "Rotate the signing key before it expires.",
    );
    let Outcome::Reply(Reply {
        body: CommandAnswer::Topic(answer),
        ..
    }) = super::super::topic_tree::preview(
        &bus,
        &repository,
        &Actor::TEST_PRINCIPAL,
        &tree,
        title,
        pitch,
    )
    else {
        panic!("expected a published tree")
    };
    let grouping = answer.grouping.expect("a preview carries its grouping");
    let TaskRoute::Pick { topic, .. } = &grouping.proposal else {
        panic!("expected a proposed topic, got {:?}", grouping.proposal)
    };

    let own: Vec<String> = format!("{title} {pitch}")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut segments = topic.as_str().split('/').skip(1);
    let mut above = Vec::new();
    for words in &grouping.seat_words {
        for word in words {
            assert_eq!(
                word.own,
                own.contains(&word.word.to_ascii_lowercase()),
                "{} is marked by whether the previewed text wrote it",
                word.word
            );
        }
        let named = (words.iter().map(|word| word.word.as_str()))
            .find(|word| !above.contains(word))
            .expect("every named level lists the word it is named from");
        assert_eq!(
            segments.next(),
            Some(named),
            "each segment is its group's heaviest listed word not named above"
        );
        above.push(named);
    }
    assert_eq!(segments.next(), None, "every segment is accounted for");
    assert!(
        grouping
            .seat_words
            .iter()
            .flatten()
            .any(|word| word.word == "vault" && !word.own),
        "the companion's `vault` is listed but the preview only wrote `vaults`"
    );
    clean(&root, bus);
}
