use super::wire::{Decoder, Encoder, Wire};
use super::*;
use df_session::submission::take_refusal_diagnostic;

fn encoder() -> Encoder {
    Encoder {
        bytes: Vec::new(),
        maximum: 4096,
        allocation_remaining: 8192,
        allocation_limit: 8192,
        items_remaining: 1024,
        items_limit: 1024,
        maximum_text_bytes: 16,
    }
}
fn assert_budget(budget: &str, actual: usize, limit: usize) {
    let detail = take_refusal_diagnostic().unwrap();
    assert_eq!(detail.step, "checkpoint-codec-budget");
    assert_eq!(
        detail.cause,
        format!("Capacity budget={budget} actual={actual} limit={limit}")
    );
}
#[test]
fn codec_item_budget_refusal_records_actual_cumulative_items_and_limit() {
    let _ = take_refusal_diagnostic();
    let mut output = encoder();
    assert_eq!(
        vec![0u8; 1025].write(&mut output),
        Err(CodecError::Capacity)
    );
    assert_budget("collection_items", 1025, 1024);
    let bytes = 1025u32.to_be_bytes();
    let mut input = Decoder {
        bytes: &bytes,
        offset: 0,
        allocation_remaining: 8192,
        allocation_limit: 8192,
        items_remaining: 1024,
        items_limit: 1024,
        maximum_text_bytes: 16,
    };
    assert_eq!(Vec::<u8>::read(&mut input), Err(CodecError::Capacity));
    assert_budget("collection_items", 1025, 1024);
}
#[test]
fn codec_text_bytes_refusal_records_length_without_the_text() {
    let _ = take_refusal_diagnostic();
    assert_eq!(
        "x".repeat(17).write(&mut encoder()),
        Err(CodecError::Capacity)
    );
    assert_budget("text_bytes", 17, 16);
    let bytes = 17u32.to_be_bytes();
    let mut input = Decoder {
        bytes: &bytes,
        offset: 0,
        allocation_remaining: 8192,
        allocation_limit: 8192,
        items_remaining: 1024,
        items_limit: 1024,
        maximum_text_bytes: 16,
    };
    assert_eq!(String::read(&mut input), Err(CodecError::Capacity));
    assert_budget("text_bytes", 17, 16);
}
#[test]
fn codec_document_and_allocation_refusals_name_distinct_budgets() {
    let _ = take_refusal_diagnostic();
    let mut output = encoder();
    assert_eq!(output.put(&[0; 4097]), Err(CodecError::Capacity));
    assert_budget("document_bytes", 4097, 4096);
    assert_eq!(output.allocate(8193), Err(CodecError::Capacity));
    assert_budget("allocation_bytes", 8193, 8192);
}
