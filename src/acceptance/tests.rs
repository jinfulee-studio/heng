use super::*;
use serde_json::{json, Value};

fn pair() -> (Value, Value) {
    let sample = json!({"functional":true,"quality_pass":true,"quality_bp":9500,
    "interactions":1,"hops":2,"retries":0,"p50_us":20,"p95_us":35,
    "input_tokens":10,"cached_tokens":3,"output_tokens":5,"reasoning_tokens":2,
    "code_lines":100,"interfaces":2,"dependencies":1,"maintenance_edits":2});
    let cells = ["global", "module", "component", "atom"]
        .map(|layer| json!({"key":["user","read","ok",layer],"sample":sample}));
    let baseline = json!({"version":"v1","roles":["user"],"functions":["read"],"scenarios":["ok"],"cells":cells});
    let candidate = json!({"baseline_sha256":format!("{:x}",Sha256::digest(baseline.to_string())),"candidate_sha256":"new","cells":cells});
    (baseline, candidate)
}

fn judge(b: Value, c: Value, quality: &str) -> Assessment<'_> {
    let root = tempfile::tempdir().unwrap();
    for (side, value) in [("baseline", b), ("candidate", c)] {
        let dir = root.path().join("evals/heng/optimization").join(side);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("@heng.json"), value.to_string()).unwrap();
    }
    assess(root.path(), "@heng", "new".into(), quality)
}

#[test]
fn no_local_saving_can_mask_a_regression() {
    let (b, mut c) = pair();
    let row = judge(b.clone(), c.clone(), "pass");
    assert!(row.issues.is_empty() && !row.global_gain && row.compared == 4);
    c["cells"][3]["sample"]["code_lines"] = json!(50);
    assert!(!judge(b.clone(), c.clone(), "pass").global_gain);
    c["cells"][0]["sample"]["interactions"] = json!(0);
    let row = judge(b.clone(), c.clone(), "pass");
    assert!(row.global_gain && row.issues.is_empty());
    for i in 0..4 {
        for (key, value) in c["cells"][i]["sample"].as_object().unwrap() {
            let mut worse = c.clone();
            worse["cells"][i]["sample"][key] = match key.as_str() {
                "quality_bp" => json!(9499),
                "functional" | "quality_pass" => json!(false),
                "interactions" => json!(2),
                "code_lines" => json!(101),
                _ => json!(value.as_u64().unwrap() + 1),
            };
            assert!(
                !judge(b.clone(), worse, "pass").issues.is_empty(),
                "{i} {key}"
            );
        }
    }
    for q in ["limited", "unverified", "fail", "unexamined"] {
        assert!(!judge(b.clone(), c.clone(), q).issues.is_empty());
    }
}

#[test]
fn incomplete_changed_or_duplicate_matrix_never_passes() {
    let (b, c) = pair();
    let mut edits = vec![c.clone(); 7];
    edits[0]["cells"].as_array_mut().unwrap().pop();
    edits[1]["cells"][1] = c["cells"][0].clone();
    edits[2]["candidate_sha256"] = json!("old");
    edits[3]["cells"][0]["sample"]
        .as_object_mut()
        .unwrap()
        .remove("input_tokens");
    edits[4]["cells"][0]["sample"]["p95_us"] = json!(10);
    edits[5]["cells"][0]["sample"]["extra"] = json!(1);
    edits[6]["cells"][1]["sample"]["hops"] = json!(-1);
    for e in edits {
        assert!(!judge(b.clone(), e, "pass").issues.is_empty());
    }
    let mut changed = b.clone();
    changed["roles"] = json!(["new"]);
    assert!(!judge(changed, c.clone(), "pass").issues.is_empty());
    for key in ["roles", "functions", "scenarios"] {
        let (mut bad, mut next) = pair();
        bad[key] = json!(["a", "b"]);
        next["baseline_sha256"] = json!(format!("{:x}", Sha256::digest(bad.to_string())));
        assert!(!judge(bad, next, "pass").issues.is_empty());
    }
}

#[test]
fn invalid_measurements_do_not_echo_values() {
    let (b, mut c) = pair();
    c["cells"][0]["sample"]["hops"] = json!("sensitive-value");
    let row = judge(b, c, "pass");
    assert_eq!(row.issues.len(), 1);
    assert!(!row.issues[0].contains("sensitive-value"));
}

#[test]
fn reject_positional_samples() {
    let (b, mut c) = pair();
    c["cells"][0]["sample"] = json!([true, true, 9500, 1, 2, 0, 20, 35, 10, 3, 5, 2, 100, 2, 1, 2]);
    assert!(!judge(b, c, "pass").issues.is_empty());
}

fn reviewed(b: &Value, c: &Value, r: &Value) -> Assessment<'static> {
    let root = tempfile::tempdir().unwrap();
    for (side, value) in [("baseline", b), ("candidate", c), ("review", r)] {
        let dir = root.path().join("evals/heng/optimization").join(side);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("@heng.json"), value.to_string()).unwrap();
    }
    assess(root.path(), "@heng", "new".into(), "pass")
}
fn bind(b: &Value, c: &mut Value, r: &mut Value) {
    c["baseline_sha256"] = json!(format!("{:x}", Sha256::digest(b.to_string())));
    r["baseline_sha256"] = c["baseline_sha256"].clone();
    r["candidate_file_sha256"] = json!(format!("{:x}", Sha256::digest(c.to_string())));
}

#[test]
fn missing_requires_matching_independent_traces_on_both_sides() {
    let (mut b, mut c) = pair();
    for i in 2..=3 {
        b["cells"][i]["sample"] = Value::Null;
        for field in c["cells"][i]["sample"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            *field = Value::Null;
        }
    }
    let run = json!({"exit_code":3,"calls":[1,2,0,0]});
    let mut r = json!({"stops":[{"key":["user","read","ok"],"expected_exit":3,
        "baseline_runs":[run],"candidate_runs":[run]}]});
    bind(&b, &mut c, &mut r);
    assert_eq!(
        judge(b.clone(), c.clone(), "pass").status,
        State::MissingEvidence
    );
    let row = reviewed(&b, &c, &r);
    assert_eq!(row.status, State::Pass);
    assert_eq!(row.compared, 2);
    assert_eq!(row.cells[3].status, State::NotApplicable);
    for invalid in [
        json!([]),
        json!([{"exit_code":2,"calls":[1,2,0,0]}]),
        json!([{"exit_code":3,"calls":[1,0,1,0]}]),
        json!([{"exit_code":3,"calls":[1,2,1,0]}]),
    ] {
        let mut bad = r.clone();
        bad["stops"][0]["candidate_runs"] = invalid;
        assert_eq!(reviewed(&b, &c, &bad).status, State::MissingEvidence);
    }
    c["cells"][0]["sample"]["interactions"] = json!(0);
    assert_eq!(reviewed(&b, &c, &r).status, State::MissingEvidence);
    c["cells"][2]["status"] = json!("not_applicable");
    bind(&b, &mut c, &mut r);
    assert_eq!(reviewed(&b, &c, &r).status, State::MissingEvidence);
}

#[test]
fn increases_require_a_matched_counterfactual_and_global_gain() {
    let (b, mut c) = pair();
    let mut without = b["cells"][1]["sample"].clone();
    without["functional"] = json!(false);
    let mut r = json!({"costs":[{"key":["user","read","ok","module"],"metric":"code_lines",
        "reason":"private-review","without":without}]});
    c["cells"][1]["sample"]["code_lines"] = json!(101);
    bind(&b, &mut c, &mut r);
    assert_eq!(reviewed(&b, &c, &r).status, State::Fail);
    c["cells"][0]["sample"]["hops"] = json!(1);
    bind(&b, &mut c, &mut r);
    let row = reviewed(&b, &c, &r);
    assert_eq!(row.status, State::Pass);
    assert_eq!(row.necessary_costs.len(), 1);
    assert!(!serde_json::to_string(&row)
        .unwrap()
        .contains("private-review"));
    let mut bad = r.clone();
    bad["costs"][0]["without"]["functional"] = json!(true);
    assert_eq!(reviewed(&b, &c, &bad).status, State::Fail);
    c["cells"][2]["sample"]["quality_bp"] = json!(9499);
    bind(&b, &mut c, &mut r);
    assert_eq!(reviewed(&b, &c, &r).status, State::Fail);
}

#[test]
fn slower_measurements_cannot_establish_equivalence() {
    let (b, mut c) = pair();
    c["cells"][0]["sample"]["p95_us"] = json!(36);
    assert_eq!(judge(b, c, "pass").status, State::MissingEvidence);
}
