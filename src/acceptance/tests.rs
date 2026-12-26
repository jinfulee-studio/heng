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
