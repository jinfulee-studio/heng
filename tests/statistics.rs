use heng_engine::stats::*;

fn close(v: Option<f64>, expected: f64) {
    assert!((v.unwrap() - expected).abs() < 1e-10, "{v:?} vs {expected}");
}

#[test]
fn exact_binomial_upper_matches_inversion_table() {
    // 独立对照：逐项相加 C(n,j)p^j(1-p)^(n-j)，二分使和等于 0.05。
    for (k, n, p) in [
        (0, 59, 0.04950760988823),
        (0, 299, 0.00996914679290),
        (0, 29, 0.09814462767730),
        (1, 59, 0.07789792151882),
        (7, 13, 0.77604460578868),
        (8, 11, 0.92117995433397),
        (5, 5, 1.),
    ] {
        close(upper(k, n), p);
    }
    assert_eq!(upper(0, 0), None);
    assert_eq!(upper(3, 2), None);
    let big = upper(5000, 10000).unwrap();
    assert!((0.508..0.509).contains(&big));
}

#[test]
fn zero_errors_needs_both_denominators_at_the_boundary() {
    for (p, n) in [(0.05, 59), (0.01, 299), (0.1, 29)] {
        assert_eq!(required(p), Some(n));
        assert!(upper(0, n).unwrap() <= p && upper(0, n - 1).unwrap() > p);
    }
    for p in [0., -1., 1., f64::NAN] {
        assert!(required(p).is_none());
    }
}

fn ratings(s: &str) -> Vec<Option<String>> {
    s.chars()
        .map(|v| (v != '-').then(|| v.to_string()))
        .collect()
}

#[test]
fn nominal_coincidences_weight_units_with_missing_raters() {
    // 有效边际 A=4 B=3，观察不一致 2，随机期望 24/6。
    close(alpha(&["aab", "aa-", "-bb", "--c"].map(ratings)), 0.5);
    close(alpha(&["ab", "ba"].map(ratings)), -0.5);
    close(alpha(&["aa", "bb"].map(ratings)), 1.);
    assert_eq!(alpha(&["a-", "b-"].map(ratings)), None);
    assert_eq!(alpha(&["aa", "aa"].map(ratings)), None);
}

#[test]
fn seeded_bootstrap_matches_pair_count_reference() {
    // 两人二分类可直接手算 1 - 分歧行数 * (2n-1)/(A*B)。
    // 同种子 2000 次重抽，左尾第 50 项有 5 行分歧，边际 17 与 23。
    let rows = [
        vec![ratings("aa"); 9],
        vec![ratings("bb"); 9],
        vec![ratings("ab"); 2],
    ]
    .concat();
    close(alpha(&rows), 0.805);
    close(bootstrap_lower(&rows), 1. - 5. * 39. / (17. * 23.));
    assert_eq!(bootstrap_lower(&rows), bootstrap_lower(&rows));
    assert_eq!(bootstrap_lower(&[]), None);
    assert_eq!(bootstrap_lower(&["aa", "bb"].map(ratings)), None);
}

#[test]
fn pooled_within_object_gap_ignores_between_object_shift() {
    // SS = 2+2，df = 1+2，单次测量没有自由度。
    close(
        minimum_gap(&[vec![1., 3.], vec![90., 91., 92.], vec![400.]]),
        1.96 * (8.0_f64 / 3.).sqrt(),
    );
    close(minimum_gap(&[vec![5., 5.], vec![9., 9.]]), 0.);
    assert_eq!(minimum_gap(&[vec![5.], vec![]]), None);
}

#[test]
fn four_loss_baselines_and_incomplete_costs() {
    let mut c = Costs {
        prevalence: Some(0.25),
        miss_cost: Some(8.),
        false_cost: Some(4.),
        current_miss: Some(0.5),
        current_false: Some(0.25),
    };
    assert_eq!(
        c.compare(Some(0.125), Some(0.25)),
        Some(Loss {
            current: 1.75,
            allow_all: 2.,
            block_all: 3.,
            tool: 1.
        })
    );
    assert_eq!(c.compare(None, Some(0.5)), None);
    c.false_cost = None;
    assert_eq!(c.compare(Some(0.), Some(0.)), None);
    assert_eq!(c.parts(Some(0.5), Some(0.5)), [Some(1.), None]);
    c.prevalence = Some(2.);
    assert!(!c.valid());
}

#[test]
fn period_loss_budget_has_open_bounds_and_rejects_invalid_denominators() {
    use heng_engine::stats::allowed_rate;
    assert_eq!(allowed_rate(2., 100, 2.), Some(0.01));
    assert_eq!(allowed_rate(4., 50, 2.), Some(0.04));
    assert_eq!(allowed_rate(0., 1, 1.), None);
    for budget in [1., 500.] {
        let p = allowed_rate(budget, 1, 1.).unwrap();
        assert!(p > 0. && p < 1.);
    }
    assert_eq!(allowed_rate(1., 0, 1.), None);
    assert_eq!(allowed_rate(1., 1, 0.), None);
    assert_eq!(allowed_rate(-1., 1, 2.), None);
}

#[test]
fn bootstrap_skips_unpairable_rows_before_sampling() {
    let mut rows = [
        vec![ratings("aa"); 6],
        vec![ratings("bb"); 6],
        vec![ratings("ab"); 2],
    ]
    .concat();
    let before = bootstrap_lower(&rows);
    assert!(before.is_some());
    rows.extend(vec![ratings("a-"); 100]);
    assert_eq!(bootstrap_lower(&rows), before);
}
