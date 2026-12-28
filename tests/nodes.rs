use openvfx::definitions;

#[test]
fn every_node_has_an_about() {
    for node in definitions().as_array().unwrap() {
        let kind = node["type"].as_str().unwrap();
        assert!(
            node["about"].as_str().is_some_and(|s| !s.trim().is_empty()),
            "{kind} needs a non-empty about"
        );
    }
}

#[test]
fn visible_parameters_have_short_hints() {
    for node in definitions().as_array().unwrap() {
        let kind = node["type"].as_str().unwrap();
        for param in node["params"].as_array().unwrap() {
            if param["hidden"] == true {
                continue;
            }
            let key = param["key"].as_str().unwrap();
            let hint = param["hint"].as_str().unwrap_or_default();
            assert!(!hint.trim().is_empty(), "{kind}.{key} needs a hint");
            let length = hint.chars().count();
            assert!(
                length <= 140,
                "{kind}.{key} hint is {length} characters, maximum is 140"
            );
        }
    }
}
