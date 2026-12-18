//! Regression 012: resolving a multi-document transaction
//! scanned the target list for every plan (and again for
//! every compensating rollback), so resolution was quadratic
//! in the number of documents. Resolution now goes through
//! one index built once; this pins the observable contract
//! at a scale where the scan mattered: plans in reverse
//! target order all land on their own documents, in plan
//! order.

use palim_core::{Document, DocumentPlan, MultiDocumentTransaction, VerifiedTransaction};

#[test]
fn many_plans_resolve_against_reversed_targets() {
    const COUNT: usize = 2_000;
    let ids: Vec<String> = (0..COUNT).map(|index| format!("doc{index}")).collect();
    let mut documents: Vec<Document> = (0..COUNT)
        .map(|index| {
            let mut document = Document::untitled();
            document.insert(0, &format!("old{index}")).unwrap();
            document
        })
        .collect();
    let plans: Vec<DocumentPlan> = (0..COUNT)
        .rev()
        .map(|index| DocumentPlan {
            id: ids[index].clone(),
            transaction: VerifiedTransaction::whole_document(
                &format!("old{index}"),
                format!("new{index}"),
            ),
        })
        .collect();
    let transaction = MultiDocumentTransaction::new(plans);
    let mut targets: Vec<(&str, &mut Document)> = ids
        .iter()
        .map(|id| id.as_str())
        .zip(documents.iter_mut())
        .collect();
    let applied = transaction.apply(&mut targets).unwrap();
    drop(targets);
    assert_eq!(applied.len(), COUNT);
    /* Applied records come back in plan order. */
    assert_eq!(applied[0].id, ids[COUNT - 1]);
    assert_eq!(applied[COUNT - 1].id, ids[0]);
    for (index, document) in documents.iter_mut().enumerate() {
        assert_eq!(document.table().text().unwrap(), format!("new{index}"));
    }
}
