use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::LlmError;
use crate::ranker::Tag;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AdviceResponse {
    pub pick: String,
    #[serde(default)]
    pub should_reroll: bool,
    #[serde(default)]
    pub synergy: String,
    #[serde(default)]
    pub counter_note: String,
    #[serde(default)]
    pub build_shift: String,
    #[serde(default)]
    pub confidence: String,
}

#[derive(Debug, Clone)]
pub struct AdviceHero {
    pub name: String,
    pub title: String,
    pub win_rate: f64,
    pub core_builds: Vec<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct AdvicePickedAugment {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct AdviceCandidate {
    pub name: String,
    pub rarity: String,
    pub description: String,
    pub all_win_rate: f64,
    pub all_games: u64,
    pub all_wilson: f64,
    pub top_win_rate: f64,
    pub top_games: u64,
    pub top_wilson: f64,
    pub tags: Vec<Tag>,
}

#[derive(Debug, Clone)]
pub struct AdviceRequest {
    pub hero: AdviceHero,
    pub picked: Vec<AdvicePickedAugment>,
    pub candidates: Vec<AdviceCandidate>,
    pub enemies: Vec<String>,
}

pub const SYSTEM_PROMPT: &str = "你是《英雄联盟》海克斯大乱斗（ARAM: Mayhem）的决策顾问。\
严格规则：1) 只能引用用户消息中提供的英雄、海克斯原文描述、胜率与场次数据，禁止编造未提供的机制、数值或海克斯。\
2) 若海克斯原文中无明确联动机制，synergy 必须写“无明显质变”。3) 结合 Wilson 置信下界、样本量、标签与敌方阵容给出稳健选择。\
4) 只输出一个纯 JSON 对象，不要 Markdown 代码围栏或任何解释文字。\
JSON 字段：pick（推荐海克斯名称，必须来自候选列表）、should_reroll（布尔）、synergy（与已选海克斯联动点）、\
counter_note（针对敌方阵容的考量）、build_shift（出装变阵或技能绑定提醒）、confidence（高/中/低）。\
其中 synergy、counter_note、build_shift 三项中文合计不超过 120 字。";

const DESCRIPTION_LIMIT: usize = 160;
/// AI 建议说明字段的长度上限，避免模型异常输出超长文本回显到 HUD。
const ADVICE_NOTE_CHAR_LIMIT: usize = 120;

pub fn localize_core_builds(
    core_builds: &[Vec<String>],
    items: &BTreeMap<String, String>,
) -> Vec<Vec<String>> {
    core_builds
        .iter()
        .map(|build| {
            build
                .iter()
                .map(|item_id| {
                    items
                        .get(item_id)
                        .cloned()
                        .unwrap_or_else(|| item_id.clone())
                })
                .collect()
        })
        .collect()
}

pub fn build_prompt(request: &AdviceRequest) -> (String, String) {
    let mut user = String::new();
    user.push_str(&format!(
        "【当前英雄】{}（{}），全分段基础胜率 {:.2}%\n",
        request.hero.name,
        request.hero.title,
        request.hero.win_rate * 100.0
    ));
    if !request.hero.core_builds.is_empty() {
        let builds = request
            .hero
            .core_builds
            .iter()
            .take(3)
            .map(|items| items.join("-"))
            .collect::<Vec<_>>()
            .join(" / ");
        user.push_str(&format!("【核心三件套参考】{builds}\n"));
    } else {
        user.push_str("【核心三件套参考】暂无\n");
    }

    user.push_str("【已选海克斯原文】\n");
    if request.picked.is_empty() {
        user.push_str("- 无\n");
    } else {
        for picked in &request.picked {
            user.push_str(&format!(
                "- {}：{}\n",
                picked.name,
                truncate_chars(&picked.description, DESCRIPTION_LIMIT)
            ));
        }
    }

    user.push_str("【候选海克斯（权威数据）】\n");
    for (index, candidate) in request.candidates.iter().enumerate() {
        let tags = if candidate.tags.is_empty() {
            "无".to_string()
        } else {
            candidate
                .tags
                .iter()
                .map(Tag::as_str)
                .collect::<Vec<_>>()
                .join(",")
        };
        user.push_str(&format!(
            "{}. {}（{}）\n   全分段：胜率 {:.2}%，{} 场，Wilson 下界 {:.2}%；高分段：{} 场，Wilson 下界 {:.2}%；标签：{}\n   原文：{}\n",
            index + 1,
            candidate.name,
            candidate.rarity,
            candidate.all_win_rate * 100.0,
            candidate.all_games,
            candidate.all_wilson * 100.0,
            candidate.top_games,
            candidate.top_wilson * 100.0,
            tags,
            truncate_chars(&candidate.description, DESCRIPTION_LIMIT)
        ));
    }

    user.push_str("【敌方阵容】");
    if request.enemies.is_empty() {
        user.push_str("未知\n");
    } else {
        user.push_str(&format!("{}\n", request.enemies.join("、")));
    }

    user.push_str(
        "请只返回如下纯 JSON：{\"pick\":\"候选海克斯名称\",\"should_reroll\":false,\"synergy\":\"...\",\"counter_note\":\"...\",\"build_shift\":\"...\",\"confidence\":\"高\"}",
    );

    (SYSTEM_PROMPT.to_string(), user)
}

fn truncate_chars(input: &str, limit: usize) -> String {
    let count = input.chars().count();
    if count <= limit {
        return input.to_string();
    }
    let mut truncated: String = input.chars().take(limit).collect();
    truncated.push('…');
    truncated
}

/// 容错解析 LLM 输出：支持 ```json 围栏、前后附加说明文字，并截断超长说明字段。
pub fn parse_advice_json(raw: &str) -> Result<AdviceResponse, LlmError> {
    let json_text = extract_json_object(raw)?;
    let mut advice: AdviceResponse = serde_json::from_str(&json_text).map_err(|error| {
        LlmError::Parse(format!("无法解析建议 JSON ({error}): {json_text}"))
    })?;
    advice.synergy = truncate_chars(&advice.synergy, ADVICE_NOTE_CHAR_LIMIT);
    advice.counter_note = truncate_chars(&advice.counter_note, ADVICE_NOTE_CHAR_LIMIT);
    advice.build_shift = truncate_chars(&advice.build_shift, ADVICE_NOTE_CHAR_LIMIT);
    Ok(advice)
}

fn extract_json_object(raw: &str) -> Result<String, LlmError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(LlmError::Parse("LLM 返回空内容".to_string()));
    }

    let mut stripped = trimmed;
    if let Some(rest) = stripped.strip_prefix("```") {
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        stripped = rest.trim_start();
        if let Some(end) = stripped.rfind("```") {
            stripped = &stripped[..end];
        }
        stripped = stripped.trim();
    }

    if let Ok(value) = serde_json::from_str::<serde_json::Value>(stripped) {
        if value.is_object() {
            return Ok(stripped.to_string());
        }
    }

    let start = stripped
        .find('{')
        .ok_or_else(|| LlmError::Parse(format!("响应中未找到 JSON 对象: {trimmed}")))?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut end_index = None;
    for (offset, ch) in stripped[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end_index = Some(start + offset + ch.len_utf8());
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end_index.ok_or_else(|| LlmError::Parse(format!("JSON 对象未闭合: {trimmed}")))?;
    Ok(stripped[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_fenced_and_wrapped_json() {
        let body = r#"{"pick":"无限循环往复","should_reroll":false,"synergy":"无明显质变","counter_note":"敌方前排较多","build_shift":"正常出装","confidence":"高"}"#;
        let plain = parse_advice_json(body).unwrap();
        assert_eq!(plain.pick, "无限循环往复");
        assert!(!plain.should_reroll);

        let fenced = format!("```json\n{body}\n```");
        assert_eq!(parse_advice_json(&fenced).unwrap(), plain);

        let wrapped = format!("好的，建议如下：\n{body}\n请参考。");
        assert_eq!(parse_advice_json(&wrapped).unwrap(), plain);
    }

    #[test]
    fn parse_fills_defaults_for_optional_fields() {
        let parsed = parse_advice_json(r#"{"pick":"珠光护手"}"#).unwrap();
        assert_eq!(parsed.pick, "珠光护手");
        assert!(!parsed.should_reroll);
        assert_eq!(parsed.synergy, "");
    }

    #[test]
    fn parse_reports_invalid_payload() {
        assert!(parse_advice_json("没有 JSON").is_err());
        assert!(parse_advice_json(r#"{"should_reroll": true}"#).is_err());
    }

    #[test]
    fn parse_truncates_overlong_advice_note_fields() {
        let long = "长".repeat(300);
        let body = format!(
            r#"{{"pick":"珠光护手","synergy":"{long}","counter_note":"{long}","build_shift":"{long}","confidence":"高"}}"#
        );
        let parsed = parse_advice_json(&body).unwrap();
        assert_eq!(parsed.pick, "珠光护手");
        assert_eq!(parsed.confidence, "高");
        for field in [&parsed.synergy, &parsed.counter_note, &parsed.build_shift] {
            assert_eq!(field.chars().count(), ADVICE_NOTE_CHAR_LIMIT + 1);
            assert!(field.ends_with('…'));
        }
    }

    #[test]
    fn localize_core_builds_maps_item_ids_and_falls_back_to_raw_id() {
        let mut items = BTreeMap::new();
        items.insert("6655".to_string(), "卢登的回声".to_string());
        items.insert("3089".to_string(), "灭世者的死亡之帽".to_string());
        let localized = localize_core_builds(
            &[vec!["6655".to_string(), "3089".to_string(), "9999".to_string()]],
            &items,
        );
        assert_eq!(
            localized,
            vec![vec![
                "卢登的回声".to_string(),
                "灭世者的死亡之帽".to_string(),
                "9999".to_string()
            ]]
        );
    }

    #[test]
    fn prompt_contains_authoritative_context_and_anti_hallucination_rules() {
        let mut items = BTreeMap::new();
        items.insert("6655".to_string(), "卢登的回声".to_string());
        items.insert("3089".to_string(), "灭世者的死亡之帽".to_string());
        let request = AdviceRequest {
            hero: AdviceHero {
                name: "拉克丝".to_string(),
                title: "光辉女郎".to_string(),
                win_rate: 0.489896,
                core_builds: localize_core_builds(
                    &[vec!["6655".to_string(), "3089".to_string()]],
                    &items,
                ),
            },
            picked: vec![AdvicePickedAugment {
                name: "珠光护手".to_string(),
                description: "你的技能可以造成暴击。".to_string(),
            }],
            candidates: vec![AdviceCandidate {
                name: "无限循环往复".to_string(),
                rarity: "prismatic".to_string(),
                description: "获得数值技能急速。".to_string(),
                all_win_rate: 0.514283,
                all_games: 63399,
                all_wilson: 0.51024,
                top_win_rate: 0.508391,
                top_games: 3039,
                top_wilson: 0.491,
                tags: vec![Tag::HighEloGem],
            }],
            enemies: vec!["赛恩".to_string(), "奥恩".to_string()],
        };
        let (system, user) = build_prompt(&request);
        assert!(system.contains("禁止编造"));
        assert!(system.contains("无明显质变"));
        assert!(user.contains("拉克丝"));
        assert!(user.contains("核心三件套参考"));
        assert!(user.contains("卢登的回声-灭世者的死亡之帽"));
        assert!(user.contains("珠光护手"));
        assert!(user.contains("无限循环往复"));
        assert!(user.contains("high_elo_gem"));
        assert!(user.contains("赛恩、奥恩"));
        assert!(user.contains("should_reroll"));
    }
}
