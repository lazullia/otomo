//! physics3.json のパーサー（公開の JSON 仕様から独自実装）。
//! Live2D Open Software License の Framework 物理計算自体は公開版には含めていない。
//!
//! 拠った公開の文書:
//! - Live2D 社の CubismSpecs の「physics3.json File Format Specifications」（FileFormats/physics3.json.md の JSON Schema）:
//!   項目の名前・型・必須かどうか・説明（例: Vertex の Mobility「Shaking influence」、Delay「Reaction time」、
//!   Acceleration「Overall acceleration」、Radius「Radius of pendulum」、Output の VertexIndex「Number (0 origin) of parent pendulum」）
//! - Editor マニュアル「物理演算について」「物理演算の設定方法」: 項目の意味の言葉の説明（揺れやすさ・反応速度・収束の速さ・長さ・入力の正規化）
//! - SDK マニュアル「Physics」: Gravity・Wind は SDK の Options で上書きされ、既定は Gravity (0, −1)・Wind (0, 0)
//!
//! これらの文書には、振り子の動きの式（Mobility・Delay・Acceleration・Radius がどう効くか、Fps での刻み方、
//! 出力の X・Angle の値の出し方、Scale・Weight・Reflect の掛け方、多段の振り子のつながり）が書かれていない。
//! r8 では推測で埋めないため計算を作らなかった（README §12.3）。r9 でオーナーの許可を受け、計算は Framework のソースを
//! ここは仕様の項目を読み、必須の項目と数の食い違いを確かめるだけ（物理の揺れ計算自体は公開版には含めない）。

use std::path::Path;

use serde_json::Value;

/// 入力・出力の種類（仕様の「Type X or Angle」。r9: Framework の CubismPhysics が Y も受けるので Y も読む）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    X,
    Y,
    Angle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub target: String,
    pub id: String,
    pub weight: f32,
    pub kind: Kind,
    pub reflect: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub target: String,
    pub id: String,
    /// 振り子の番号（r9: 負の値も読めるよう i64。Framework は 1 未満・振り子の数以上を飛ばす）
    pub vertex_index: i64,
    pub scale: f32,
    pub weight: f32,
    pub kind: Kind,
    pub reflect: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Vertex {
    pub position: [f32; 2],
    pub mobility: f32,
    pub delay: f32,
    pub acceleration: f32,
    pub radius: f32,
}

/// 正規化の値（Minimum・Default・Maximum）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Norm {
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub id: String,
    /// Meta.PhysicsDictionary の Name（無ければ空）
    pub name: String,
    pub inputs: Vec<Input>,
    pub outputs: Vec<Output>,
    pub vertices: Vec<Vertex>,
    pub norm_position: Norm,
    pub norm_angle: Norm,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Physics {
    pub version: f32,
    /// Meta.Fps（仕様で任意）
    pub fps: Option<f32>,
    pub gravity: [f32; 2],
    pub wind: [f32; 2],
    /// Meta の数（PhysicsSettingCount・TotalInputCount・TotalOutputCount・VertexCount）
    pub meta_counts: [usize; 4],
    pub settings: Vec<Setting>,
}

fn num(v: &Value, key: &str, at: &str) -> Result<f32, String> {
    v.get(key)
        .and_then(Value::as_f64)
        .map(|x| x as f32)
        .ok_or_else(|| format!("physics3: {at} の {key} が無いか数でない"))
}

fn text(v: &Value, key: &str, at: &str) -> Result<String, String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("physics3: {at} の {key} が無いか文字でない"))
}

fn flag(v: &Value, key: &str, at: &str) -> Result<bool, String> {
    v.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("physics3: {at} の {key} が無いか真偽でない"))
}

fn vec2(v: &Value, key: &str, at: &str) -> Result<[f32; 2], String> {
    let o = v
        .get(key)
        .ok_or_else(|| format!("physics3: {at} の {key} が無い"))?;
    Ok([num(o, "X", key)?, num(o, "Y", key)?])
}

fn kind(v: &Value, at: &str) -> Result<Kind, String> {
    match text(v, "Type", at)?.as_str() {
        "X" => Ok(Kind::X),
        "Y" => Ok(Kind::Y),
        "Angle" => Ok(Kind::Angle),
        o => Err(format!(
            "physics3: {at} の Type「{o}」は X・Y・Angle のどれでもない"
        )),
    }
}

fn norm(v: &Value, key: &str, at: &str) -> Result<Norm, String> {
    let o = v
        .get(key)
        .ok_or_else(|| format!("physics3: {at} の Normalization.{key} が無い"))?;
    Ok(Norm {
        min: num(o, "Minimum", key)?,
        default: num(o, "Default", key)?,
        max: num(o, "Maximum", key)?,
    })
}

fn arr<'a>(v: &'a Value, key: &str, at: &str) -> Result<&'a [Value], String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .ok_or_else(|| format!("physics3: {at} の {key} が無いか配列でない"))
}

impl Physics {
    /// JSON の文字列から読む（仕様の必須の項目が無ければ誤り）。
    pub fn parse(s: &str) -> Result<Self, String> {
        let j: Value = serde_json::from_str(s).map_err(|e| format!("physics3: {e}"))?;
        let version = num(&j, "Version", "頭")?;
        let meta = j.get("Meta").ok_or("physics3: Meta が無い")?;
        let forces = meta
            .get("EffectiveForces")
            .ok_or("physics3: Meta.EffectiveForces が無い")?;
        let dict: Vec<(String, String)> = arr(meta, "PhysicsDictionary", "Meta")?
            .iter()
            .map(|d| {
                Ok((
                    text(d, "Id", "PhysicsDictionary")?,
                    text(d, "Name", "PhysicsDictionary")?,
                ))
            })
            .collect::<Result<_, String>>()?;
        let meta_counts = [
            num(meta, "PhysicsSettingCount", "Meta")? as usize,
            num(meta, "TotalInputCount", "Meta")? as usize,
            num(meta, "TotalOutputCount", "Meta")? as usize,
            num(meta, "VertexCount", "Meta")? as usize,
        ];
        let mut settings = Vec::new();
        for (k, s) in arr(&j, "PhysicsSettings", "頭")?.iter().enumerate() {
            let at = format!("PhysicsSettings[{k}]");
            let id = text(s, "Id", &at)?;
            let name = dict
                .iter()
                .find(|(i, _)| *i == id)
                .map(|(_, n)| n.clone())
                .unwrap_or_default();
            let inputs = arr(s, "Input", &at)?
                .iter()
                .map(|i| {
                    let src = i
                        .get("Source")
                        .ok_or(format!("physics3: {at} の Input.Source が無い"))?;
                    Ok(Input {
                        target: text(src, "Target", &at)?,
                        id: text(src, "Id", &at)?,
                        weight: num(i, "Weight", &at)?,
                        kind: kind(i, &at)?,
                        reflect: flag(i, "Reflect", &at)?,
                    })
                })
                .collect::<Result<_, String>>()?;
            let outputs = arr(s, "Output", &at)?
                .iter()
                .map(|o| {
                    let d = o
                        .get("Destination")
                        .ok_or(format!("physics3: {at} の Output.Destination が無い"))?;
                    Ok(Output {
                        target: text(d, "Target", &at)?,
                        id: text(d, "Id", &at)?,
                        vertex_index: num(o, "VertexIndex", &at)? as i64,
                        scale: num(o, "Scale", &at)?,
                        weight: num(o, "Weight", &at)?,
                        kind: kind(o, &at)?,
                        reflect: flag(o, "Reflect", &at)?,
                    })
                })
                .collect::<Result<_, String>>()?;
            let vertices = arr(s, "Vertices", &at)?
                .iter()
                .map(|v| {
                    Ok(Vertex {
                        position: vec2(v, "Position", &at)?,
                        mobility: num(v, "Mobility", &at)?,
                        delay: num(v, "Delay", &at)?,
                        acceleration: num(v, "Acceleration", &at)?,
                        radius: num(v, "Radius", &at)?,
                    })
                })
                .collect::<Result<_, String>>()?;
            let n = s
                .get("Normalization")
                .ok_or(format!("physics3: {at} の Normalization が無い"))?;
            settings.push(Setting {
                id,
                name,
                inputs,
                outputs,
                vertices,
                norm_position: norm(n, "Position", &at)?,
                norm_angle: norm(n, "Angle", &at)?,
            });
        }
        Ok(Self {
            version,
            fps: meta.get("Fps").and_then(Value::as_f64).map(|x| x as f32),
            gravity: vec2(forces, "Gravity", "EffectiveForces")?,
            wind: vec2(forces, "Wind", "EffectiveForces")?,
            meta_counts,
            settings,
        })
    }

    pub fn load(p: &Path) -> Result<Self, String> {
        Self::parse(&std::fs::read_to_string(p).map_err(|e| format!("physics3: {e}"))?)
    }

    /// 仕様の範囲で確かめられる食い違い（Meta の数と中身の数、VertexIndex が振り子の数を超える、Target が Parameter でない）。
    pub fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        let real = [
            self.settings.len(),
            self.settings.iter().map(|s| s.inputs.len()).sum(),
            self.settings.iter().map(|s| s.outputs.len()).sum(),
            self.settings.iter().map(|s| s.vertices.len()).sum(),
        ];
        for (k, name) in [
            "PhysicsSettingCount",
            "TotalInputCount",
            "TotalOutputCount",
            "VertexCount",
        ]
        .iter()
        .enumerate()
        {
            if real[k] != self.meta_counts[k] {
                out.push(format!(
                    "Meta.{name} {} と中身の数 {} が違う",
                    self.meta_counts[k], real[k]
                ));
            }
        }
        for s in &self.settings {
            for o in &s.outputs {
                if o.vertex_index < 0 || o.vertex_index as usize >= s.vertices.len() {
                    out.push(format!(
                        "{} の出力 {} の VertexIndex {} が振り子の数 {} 以上",
                        s.id,
                        o.id,
                        o.vertex_index,
                        s.vertices.len()
                    ));
                }
            }
            for t in s
                .inputs
                .iter()
                .map(|i| &i.target)
                .chain(s.outputs.iter().map(|o| &o.target))
            {
                if t != "Parameter" {
                    out.push(format!("{} に Target「{t}」がある", s.id));
                }
            }
        }
        out
    }

    /// 出力先のパラメータ ID（重なりなし、出てきた順）。
    pub fn output_ids(&self) -> Vec<&str> {
        let mut v: Vec<&str> = Vec::new();
        for o in self.settings.iter().flat_map(|s| &s.outputs) {
            if !v.contains(&o.id.as_str()) {
                v.push(&o.id);
            }
        }
        v
    }

    /// 入力のパラメータ ID（重なりなし、出てきた順）。
    pub fn input_ids(&self) -> Vec<&str> {
        let mut v: Vec<&str> = Vec::new();
        for i in self.settings.iter().flat_map(|s| &s.inputs) {
            if !v.contains(&i.id.as_str()) {
                v.push(&i.id);
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = r#"{"Version":3,"Meta":{"PhysicsSettingCount":1,"TotalInputCount":1,"TotalOutputCount":1,"VertexCount":2,"Fps":60,
        "EffectiveForces":{"Gravity":{"X":0,"Y":-1},"Wind":{"X":0,"Y":0}},"PhysicsDictionary":[{"Id":"G1","Name":"tail"}]},
        "PhysicsSettings":[{"Id":"G1","Input":[{"Source":{"Target":"Parameter","Id":"A"},"Weight":100,"Type":"Angle","Reflect":false}],
        "Output":[{"Destination":{"Target":"Parameter","Id":"B"},"VertexIndex":1,"Scale":2,"Weight":100,"Type":"X","Reflect":true}],
        "Vertices":[{"Position":{"X":0,"Y":0},"Mobility":1,"Delay":1,"Acceleration":1,"Radius":0},
                    {"Position":{"X":0,"Y":3},"Mobility":0.9,"Delay":0.8,"Acceleration":1.5,"Radius":3}],
        "Normalization":{"Position":{"Minimum":-10,"Default":0,"Maximum":10},"Angle":{"Minimum":-10,"Default":0,"Maximum":10}}}]}"#;

    #[test]
    fn reads_the_spec_fields() {
        let p = Physics::parse(SMALL).unwrap();
        assert_eq!(p.fps, Some(60.0));
        assert_eq!(p.gravity, [0.0, -1.0]);
        let s = &p.settings[0];
        assert_eq!(s.name, "tail");
        assert_eq!(s.inputs[0].kind, Kind::Angle);
        assert_eq!(
            s.outputs[0],
            Output {
                target: "Parameter".into(),
                id: "B".into(),
                vertex_index: 1,
                scale: 2.0,
                weight: 100.0,
                kind: Kind::X,
                reflect: true
            }
        );
        assert_eq!(s.vertices[1].radius, 3.0);
        assert!(p.check().is_empty());
        assert_eq!(p.output_ids(), vec!["B"]);
        assert_eq!(p.input_ids(), vec!["A"]);
    }

    #[test]
    fn finds_mismatches_and_missing_fields() {
        let bad = SMALL
            .replace("\"VertexCount\":2", "\"VertexCount\":5")
            .replace("\"VertexIndex\":1", "\"VertexIndex\":4");
        let c = Physics::parse(&bad).unwrap().check();
        assert_eq!(c.len(), 2, "{c:?}");
        assert!(Physics::parse(&SMALL.replace("\"Mobility\":0.9,", "")).is_err());
        assert_eq!(
            Physics::parse(&SMALL.replace("\"Type\":\"Angle\"", "\"Type\":\"Y\""))
                .unwrap()
                .settings[0]
                .inputs[0]
                .kind,
            Kind::Y
        );
        assert!(Physics::parse(&SMALL.replace("\"Type\":\"Angle\"", "\"Type\":\"Z\"")).is_err());
    }
}
