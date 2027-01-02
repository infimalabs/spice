use super::*;

fn expectation(name: &str, receipt: &PassReceipt) -> ReceiptExpectation {
    ReceiptExpectation::new(
        name,
        receipt.action().clone(),
        receipt.action_spec().clone(),
        receipt.input_manifest().clone(),
    )
    .unwrap()
}

#[test]
fn selected_receipts_are_revalidated_in_batch_order_at_each_lock() {
    let fixture = Fixture::new("locked-receipts");
    let store = fixture.store();
    let selected = receipt(&derive_action_key(b"selected"), b"selected result");
    let other = receipt(&derive_action_key(b"other"), b"other result");
    let missing = receipt(&derive_action_key(b"missing"), b"unregistered result");
    store.publish_batch([&selected, &other]).unwrap();
    let path = store.layout.object_path(&selected.id().unwrap());
    let expected = [
        expectation("z-selected", &selected),
        expectation("m-miss", &missing),
        expectation("a-other", &other),
    ];
    assert_eq!(store.lookup(missing.action()).unwrap(), None);
    assert_eq!(
        store.lookup(selected.action()).unwrap().as_ref(),
        Some(&selected)
    );
    assert_eq!(
        store.lookup_batch_exact(&expected).unwrap(),
        [
            Some(AdmissionAction::resolved(
                &expected[0],
                selected.id().unwrap()
            )),
            None,
            Some(AdmissionAction::resolved(&expected[2], other.id().unwrap())),
        ]
    );

    // The same store must not trust the first lock's validation at a later lock.
    std::fs::write(&path, b"damaged receipt").unwrap();
    let corrupt = "gate-evidence::receipt-digest-mismatch";
    assert_eq!(
        store.lookup(selected.action()).unwrap_err().reason(),
        corrupt
    );
    assert_eq!(
        store.lookup_batch_exact(&expected).unwrap_err().reason(),
        corrupt
    );
    let alternative = receipt(selected.action(), b"candidate replacement");
    assert_eq!(store.publish(&alternative).unwrap_err().reason(), corrupt);

    let wrong = ReceiptExpectation::new(
        "wrong-spec",
        other.action().clone(),
        selected.typed_result().clone(),
        other.input_manifest().clone(),
    )
    .unwrap();
    assert_eq!(
        store
            .lookup_batch_exact(&[wrong, expected[0].clone()])
            .unwrap_err()
            .reason(),
        "gate-evidence::receipt-authority-mismatch"
    );
    assert_eq!(
        store
            .lookup_batch_exact(&[expected[0].clone(), expected[0].clone()])
            .unwrap_err()
            .reason(),
        "gate-evidence::admission-actions-invalid"
    );
}
