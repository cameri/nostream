use nostream_config::validate_document_and_fit;

pub fn s(merged: &serde_yaml::Value, defaults: &serde_yaml::Value) {
    let _ = validate_document_and_fit(merged, defaults);
}

pub fn t(merged: &serde_yaml::Value, defaults: &serde_yaml::Value) {
    let _ = nostream_config::validate_document_and_fit(merged, defaults);
}
