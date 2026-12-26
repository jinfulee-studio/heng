use super::*;
use serde_json::json;

fn module() -> Facts {
    Facts {
        independent_use: Some(true),
        independent_version: Some(true),
        stable_interface: Some(true),
        independent_test: Some(true),
        single_operation: Some(true),
        reusable: Some(true),
        sensitive_data: Some(false),
        private_dependencies: Some(false),
        private_history: Some(false),
        private_rules: Some(false),
        redistribution_allowed: Some(true),
        dependency_licenses_verified: Some(true),
        independent_review: Some(true),
        ..Facts::default()
    }
}

#[test]
fn independent_delivery_matters_more_than_operation_count() {
    let mut f = module();
    for single in [Some(true), Some(false), None] {
        f.single_operation = single;
        let c = classify(&f);
        assert_eq!(c.layer, Layer::Module);
        assert_eq!(c.visibility, Visibility::PublicCandidate);
        assert!(!c.publication_authorized);
    }
    f.independent_use = Some(false);
    f.independent_version = Some(false);
    f.parent = Some("container".into());
    assert_eq!(classify(&f).layer, Layer::InsufficientEvidence);
    f.single_operation = Some(false);
    assert_eq!(classify(&f).layer, Layer::Component);
    assert_eq!(classify(&f).visibility, Visibility::Pending);
    f.single_operation = Some(true);
    f.stable_interface = None;
    assert_eq!(classify(&f).layer, Layer::Atom);
    assert_eq!(classify(&f).visibility, Visibility::Pending);
    f.parent = None;
    assert_eq!(classify(&f).missing, ["parent"]);
}

#[test]
fn missing_and_negative_values_never_enable_publication() {
    let old = classify(&Facts::default());
    assert_eq!(old.layer, Layer::InsufficientEvidence);
    assert_eq!(old.visibility, Visibility::Pending);
    let baseline = serde_json::to_value(module()).unwrap();
    for (key, value) in baseline.as_object().unwrap() {
        if value.is_null() || key == "single_operation" {
            continue;
        }
        let mut f = baseline.clone();
        f[key] = json!(null);
        let c = classify(&serde_json::from_value(f.clone()).unwrap());
        assert!(c.missing.contains(key), "{key}");
        assert_eq!(c.visibility, Visibility::Pending, "{key}");
        f[key] = json!(!value.as_bool().unwrap());
        let c = classify(&serde_json::from_value(f).unwrap());
        assert_ne!(c.visibility, Visibility::PublicCandidate, "{key}");
        if key.starts_with("independent_") && key != "independent_review"
            || key == "stable_interface"
        {
            assert_eq!(c.layer, Layer::InsufficientEvidence, "{key}");
        }
    }
}

#[test]
fn private_facts_win_even_with_contradictions_or_missing_evidence() {
    for (key, value) in [
        ("sensitive_data", true),
        ("private_rules", true),
        ("private_history", true),
        ("private_dependencies", true),
        ("redistribution_allowed", false),
    ] {
        let mut f = serde_json::to_value(module()).unwrap();
        f[key] = json!(value);
        let mut f: Facts = serde_json::from_value(f).unwrap();
        assert_eq!(classify(&f).visibility, Visibility::Private);
        f.parent = Some("container".into());
        f.reusable = None;
        let c = classify(&f);
        assert_eq!(c.layer, Layer::InsufficientEvidence);
        assert_eq!(c.visibility, Visibility::Private, "{key}");
        assert!(!c.conflicts.is_empty());
        assert_eq!(c.missing, ["reusable"]);
    }
}

#[test]
fn facts_cannot_prescribe_a_verdict_or_silently_mistype_a_risk() {
    for bad in [
        json!([]),
        json!([
            true, true, true, true, true, null, true, false, false, false, false, true, true, true,
            null
        ]),
        json!({"layer":"module"}),
        json!({"visibility":"public_candidate"}),
        json!({"sensitive_data":"false"}),
        json!({"private_rule":true}),
        json!({"parent":true}),
    ] {
        assert!(serde_json::from_value::<Facts>(bad).is_err());
    }
    assert!(
        serde_json::from_str::<Facts>(r#"{"private_rules":true,"private_rules":false}"#).is_err()
    );
    for parent in ["", "..", "name/path", "self"] {
        let f = Facts {
            parent: Some(parent.into()),
            independent_use: Some(false),
            independent_version: Some(false),
            ..module()
        };
        let c = registered("self", Some(&f), None);
        assert_eq!(c.layer, Layer::InsufficientEvidence);
        assert!(!c.conflicts.is_empty());
    }
}
