//! 结构和公开范围只取决于登记事实。工具名、路径、考试成绩都不能代替证据。
use crate::receipt::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

// 判定规则改变时递增，使旧审查和分类同步失效。
const POLICY_VERSION: u32 = 1;

/// 未登记或 null 均表示未知。禁止用缺省的 false 充当「没有风险」。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, remote = "Self")]
pub struct Facts {
    pub independent_use: Option<bool>,
    pub independent_version: Option<bool>,
    pub stable_interface: Option<bool>,
    pub independent_test: Option<bool>,
    pub single_operation: Option<bool>,
    pub parent: Option<String>,
    pub reusable: Option<bool>,
    pub sensitive_data: Option<bool>,
    pub private_dependencies: Option<bool>,
    pub private_rules: Option<bool>,
    pub private_history: Option<bool>,
    pub redistribution_allowed: Option<bool>,
    pub dependency_licenses_verified: Option<bool>,
    pub independent_review: Option<bool>,
    pub reviewed_sha256: Option<String>,
}

// serde 对普通结构体也接受按字段顺序排列的数组。每条限制都必须明确写出名称，
// 否则增加一个布尔字段就可能把私有约束错读成另一项。
impl<'de> Deserialize<'de> for Facts {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Named;
        impl<'de> serde::de::Visitor<'de> for Named {
            type Value = Facts;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("带有字段名的分类事实对象")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Facts, A::Error> {
                Facts::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }
        d.deserialize_map(Named)
    }
}

impl Serialize for Facts {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Facts::serialize(self, s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Module,
    Component,
    Atom,
    InsufficientEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    PublicCandidate,
    Private,
    Pending,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Classification {
    pub layer: Layer,
    pub visibility: Visibility,
    pub reasons: Vec<String>,
    pub missing: Vec<String>,
    pub conflicts: Vec<String>,
    pub policy_version: u32,
    pub evidence_sha256: String,
    /// 衡台没有发布权限，任何判定均不授权公开。
    pub publication_authorized: bool,
}

/// 未入卷时基于给定事实预判，不读文件，不执行工具。
pub fn classify(facts: &Facts) -> Classification {
    evaluate(facts, None, None)
}

pub(crate) fn registered(
    id: &str,
    facts: Option<&Facts>,
    version: Option<&Version>,
) -> Classification {
    evaluate(facts.unwrap_or(&Facts::default()), Some(id), version)
}

fn evaluate(f: &Facts, id: Option<&str>, version: Option<&Version>) -> Classification {
    // 先取得待审版本，后登记审查结果。两项审查输出都不能参与待审摘要。
    let input = Facts {
        independent_review: None,
        reviewed_sha256: None,
        ..f.clone()
    };
    let bytes = serde_json::to_vec(&(POLICY_VERSION, id, version, input))
        .expect("版本和事实只含 JSON 基本类型");
    let mut c = Classification {
        layer: Layer::InsufficientEvidence,
        visibility: Visibility::Pending,
        reasons: Vec::new(),
        missing: Vec::new(),
        conflicts: Vec::new(),
        policy_version: POLICY_VERSION,
        evidence_sha256: format!("{:x}", Sha256::digest(bytes)),
        publication_authorized: false,
    };
    c.structure(f, id);
    if id.is_some() && version.is_none() {
        c.missing.push("version".into());
        c.reasons.push("源码或考题不完整，无法核实版本".into());
    }
    if let Some(digest) = &f.reviewed_sha256 {
        if digest != &c.evidence_sha256 {
            c.conflicts
                .push("审查摘要与当前版本不符，须重新审查".into());
        }
    } else if id.is_some() && f.independent_review == Some(true) {
        c.missing.push("reviewed_sha256".into());
    }
    c.disclosure(f);
    c
}

impl Classification {
    fn structure(&mut self, f: &Facts, id: Option<&str>) {
        use Layer::*;
        let internal = f.independent_use == Some(false);
        for (key, value, required) in [
            ("independent_use", f.independent_use, true),
            ("independent_test", f.independent_test, true),
            ("independent_version", f.independent_version, !internal),
            ("single_operation", f.single_operation, internal),
            (
                "stable_interface",
                f.stable_interface,
                !internal || f.single_operation != Some(true),
            ),
        ] {
            if required && value.is_none() {
                self.missing.push(key.into());
            }
        }
        if let Some(parent) = f.parent.as_deref() {
            if !crate::registry::valid_id(parent) || Some(parent) == id {
                self.conflicts.push("上级编号无效或指向自身".into());
            }
            if f.independent_use == Some(true) || f.independent_version == Some(true) {
                self.conflicts.push("独立交付与依附上级冲突".into());
            }
        } else if f.independent_use == Some(false) {
            self.missing.push("parent".into());
        }
        if self.missing.is_empty() && self.conflicts.is_empty() && f.independent_test == Some(true)
        {
            self.layer = match (f.independent_use, f.single_operation, f.stable_interface) {
                (Some(true), _, Some(true)) if f.independent_version == Some(true) => Module,
                (Some(false), Some(false), Some(true)) => Component,
                (Some(false), Some(true), _) => Atom,
                _ => InsufficientEvidence,
            };
        }
        let reason = match self.layer {
            Module => "可独立使用和测试，有稳定接口和独立版本，可单独发布",
            Component => "有稳定接口，依附上级交付，可独立测试",
            Atom => "只做一个内部判断或动作，可独立测试",
            InsufficientEvidence if f.independent_test == Some(false) => "无法独立测试",
            InsufficientEvidence if !internal && f.independent_version == Some(false) => {
                "没有独立版本边界"
            }
            InsufficientEvidence if f.stable_interface == Some(false) => "缺少稳定接口",
            InsufficientEvidence => "分层事实不完整或互相冲突",
        };
        self.reasons.push(reason.into());
    }

    fn disclosure(&mut self, f: &Facts) {
        // 先收齐限制，即使分层失败或其他事实缺失也不得忽略已知的私有约束。
        for (field, value, reason) in [
            ("sensitive_data", f.sensitive_data, "涉及敏感数据"),
            (
                "private_dependencies",
                f.private_dependencies,
                "依赖私有资源",
            ),
            ("private_rules", f.private_rules, "含私有规则"),
            ("private_history", f.private_history, "含私有提交历史"),
            (
                "redistribution_allowed",
                f.redistribution_allowed.map(|b| !b),
                "无再分发权",
            ),
        ] {
            match value {
                None => self.missing.push(field.into()),
                Some(true) => {
                    self.visibility = Visibility::Private;
                    self.reasons.push(reason.into());
                }
                Some(false) => (),
            }
        }
        let mut verified = true;
        for (field, value, reason) in [
            ("reusable", f.reusable, "通用性不足"),
            (
                "dependency_licenses_verified",
                f.dependency_licenses_verified,
                "依赖许可尚未核实",
            ),
            (
                "independent_review",
                f.independent_review,
                "尚未通过独立审查",
            ),
        ] {
            match value {
                None => self.missing.push(field.into()),
                Some(false) => {
                    verified = false;
                    self.reasons.push(reason.into());
                }
                Some(true) => (),
            }
        }
        if self.layer != Layer::Module {
            self.reasons.push("仅模块可独立发布".into());
        } else if self.visibility != Visibility::Private {
            if verified && self.missing.is_empty() && self.conflicts.is_empty() {
                self.visibility = Visibility::PublicCandidate;
                self.reasons
                    .push("可通用，无已知私有限制，已登记权利、依赖许可和独立审查".into());
            } else {
                self.reasons.push("公开条件未全部核实".into());
            }
        }
    }
}

impl fmt::Display for Classification {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let layer = match self.layer {
            Layer::Module => "模块",
            Layer::Component => "组件",
            Layer::Atom => "最小颗粒",
            Layer::InsufficientEvidence => "证据不足",
        };
        let visibility = match self.visibility {
            Visibility::PublicCandidate => "公开候选",
            Visibility::Private => "私有",
            Visibility::Pending => "待核实",
        };
        write!(
            out,
            "{layer} / {visibility}（不自动公开） {}",
            self.reasons.join("。")
        )?;
        if !self.missing.is_empty() {
            write!(out, "。缺少 {}", self.missing.join("、"))?;
        }
        if !self.conflicts.is_empty() {
            write!(out, "。冲突 {}", self.conflicts.join("、"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
