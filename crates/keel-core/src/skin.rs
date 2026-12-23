use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    Ar,
}

impl Language {
    pub fn toggle(self) -> Self {
        match self {
            Self::En => Self::Ar,
            Self::Ar => Self::En,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneCopy {
    pub en: String,
    pub ar: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrizeTierConfig {
    pub id: String,
    pub label_en: String,
    pub label_ar: String,
    pub max_time_ms: u64,
    pub stock: u64,
    pub has_cap: bool,
    pub day_limit: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkinPack {
    pub id: String,
    pub brand_en: String,
    pub brand_ar: String,
    pub title_en: String,
    pub title_ar: String,
    pub subtitle_en: String,
    pub subtitle_ar: String,
    pub default_language: Language,
    pub hull_color: [f32; 3],
    pub accent_color: [f32; 3],
    pub glow_color: [f32; 3],
    pub surface_water_color: [f32; 3],
    pub abyss_water_color: [f32; 3],
    pub logo_path: Option<String>,
    pub zones: Vec<ZoneCopy>,
    #[serde(default)]
    pub prize_tiers: Vec<PrizeTierConfig>,
}

impl Default for SkinPack {
    fn default() -> Self {
        Self {
            id: "default-abyss".into(),
            brand_en: "KEEL ENGINE".into(),
            brand_ar: "محرك كيل".into(),
            title_en: "ABYSS RUN".into(),
            title_ar: "سباق الأعماق".into(),
            subtitle_en: "PEDAL TO DIVE".into(),
            subtitle_ar: "بدّل للغوص".into(),
            default_language: Language::En,
            hull_color: [0.95, 0.72, 0.16],
            accent_color: [0.06, 0.85, 0.92],
            glow_color: [0.15, 0.95, 0.85],
            surface_water_color: [0.04, 0.34, 0.48],
            abyss_water_color: [0.01, 0.04, 0.12],
            logo_path: None,
            zones: vec![
                ZoneCopy {
                    en: "SUNLIT REEF".into(),
                    ar: "الشعاب المضيئة".into(),
                },
                ZoneCopy {
                    en: "GLOWING KELP CANYON".into(),
                    ar: "وادي الأعشاب المتوهجة".into(),
                },
                ZoneCopy {
                    en: "SUNKEN RUINS".into(),
                    ar: "الآثار الغارقة".into(),
                },
                ZoneCopy {
                    en: "WHALE DRIFT".into(),
                    ar: "ممر الحيتان".into(),
                },
                ZoneCopy {
                    en: "ABYSSAL VAULT".into(),
                    ar: "خزينة الأعماق".into(),
                },
            ],
            prize_tiers: Vec::new(),
        }
    }
}

impl SkinPack {
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        let pack: Self = serde_json::from_str(json)?;
        let mut seen = std::collections::HashSet::with_capacity(pack.prize_tiers.len());
        for tier in &pack.prize_tiers {
            if tier.id.trim().is_empty() {
                return Err(serde::de::Error::custom("prize tier id must not be empty"));
            }
            if !seen.insert(tier.id.as_str()) {
                return Err(serde::de::Error::custom(format!(
                    "duplicate prize tier id {:?}",
                    tier.id
                )));
            }
        }
        Ok(pack)
    }
}

/// Returns a safe, value-free refusal reason naming only the field and rule
/// that failed — never echoing any value, path, or raw text from the skin JSON.
pub fn skin_refusal_reason(raw: &str, err: &serde_json::Error) -> String {
    let msg = err.to_string();
    if msg.starts_with("duplicate prize tier id") {
        return "duplicate prize tier id".into();
    }
    if msg.starts_with("prize tier id must not be empty") {
        return "empty prize tier id".into();
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return "invalid JSON".into();
    };
    let Some(obj) = val.as_object() else {
        return "skin is not an object".into();
    };
    for field in [
        "id",
        "brand_en",
        "brand_ar",
        "title_en",
        "title_ar",
        "subtitle_en",
        "subtitle_ar",
    ] {
        match obj.get(field) {
            None => return format!("missing field {field}"),
            Some(v) if !v.is_string() => return format!("{field} is not text"),
            _ => {}
        }
    }
    match obj.get("default_language") {
        None => return "missing field default_language".into(),
        Some(serde_json::Value::String(s)) if s == "en" || s == "ar" => {}
        Some(_) => return "default_language is invalid".into(),
    }
    for field in [
        "hull_color",
        "accent_color",
        "glow_color",
        "surface_water_color",
        "abyss_water_color",
    ] {
        match obj.get(field) {
            None => return format!("missing field {field}"),
            Some(serde_json::Value::Array(arr))
                if arr.len() == 3 && arr.iter().all(|v| v.is_number()) => {}
            Some(_) => return format!("{field} is not 3 numbers"),
        }
    }
    if let Some(logo) = obj.get("logo_path")
        && !logo.is_null()
        && !logo.is_string()
    {
        return "logo_path is not text".into();
    }
    match obj.get("zones") {
        None => return "missing field zones".into(),
        Some(serde_json::Value::Array(zones)) => {
            for zone in zones {
                let Some(zo) = zone.as_object() else {
                    return "zones entry is not an object".into();
                };
                for field in ["en", "ar"] {
                    match zo.get(field) {
                        None => return format!("missing field {field}"),
                        Some(v) if !v.is_string() => return format!("{field} is not text"),
                        _ => {}
                    }
                }
            }
        }
        Some(_) => return "zones is not a list".into(),
    }
    if let Some(tiers_val) = obj.get("prize_tiers") {
        let Some(tiers) = tiers_val.as_array() else {
            return "prize_tiers is not a list".into();
        };
        for tier in tiers {
            let Some(to) = tier.as_object() else {
                return "prize_tiers entry is not an object".into();
            };
            for field in ["id", "label_en", "label_ar"] {
                match to.get(field) {
                    None => return format!("missing field {field}"),
                    Some(v) if !v.is_string() => return format!("{field} is not text"),
                    _ => {}
                }
            }
            for field in ["max_time_ms", "stock", "day_limit"] {
                match to.get(field) {
                    None => return format!("missing field {field}"),
                    Some(v) if !v.is_u64() => return format!("{field} is not a number"),
                    _ => {}
                }
            }
            match to.get("has_cap") {
                None => return "missing field has_cap".into(),
                Some(v) if !v.is_boolean() => return "has_cap is not a boolean".into(),
                _ => {}
            }
        }
    }
    "invalid skin format".into()
}

impl SkinPack {
    pub fn zone_label(&self, index: usize, lang: Language) -> &str {
        if self.zones.is_empty() {
            return "";
        }
        let z = &self.zones[index.min(self.zones.len() - 1)];
        match lang {
            Language::En => &z.en,
            Language::Ar => &z.ar,
        }
    }

    /// Prize tiers that can actually be won (`max_time_ms > 0`), ordered best
    /// (strictest `max_time_ms`) first; ties keep skin order.
    pub fn prize_tiers_best_first(&self) -> Vec<&PrizeTierConfig> {
        let mut tiers: Vec<&PrizeTierConfig> = self
            .prize_tiers
            .iter()
            .filter(|t| t.max_time_ms > 0)
            .collect();
        tiers.sort_by_key(|t| t.max_time_ms);
        tiers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_skin_pack_json() {
        let skin = SkinPack::default();
        let json = serde_json::to_string_pretty(&skin).unwrap();
        let parsed = SkinPack::from_json_str(&json).unwrap();
        assert_eq!(parsed.id, skin.id);
        assert_eq!(parsed.zones.len(), 5);
        assert_eq!(parsed.zone_label(0, Language::En), "SUNLIT REEF");
        assert_eq!(parsed.zone_label(4, Language::Ar), "خزينة الأعماق");
    }
}
