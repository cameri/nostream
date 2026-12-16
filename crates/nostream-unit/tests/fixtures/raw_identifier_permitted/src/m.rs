use nostream_config::r#validate_document_and_fit as walk_fit;

pub fn s(merged: &serde_yaml::Value, defaults: &serde_yaml::Value) {
    let _ = walk_fit(merged, defaults);
    let _ = nostream_config::r#validate_document_and_fit(merged, defaults);
}
