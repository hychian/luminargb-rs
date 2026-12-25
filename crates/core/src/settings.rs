//! Los ajustes de `config.toml` que se cambian desde la interfaz: leerlos y escribirlos sin
//! tocar lo demás (comentarios y orden incluidos).

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, Value};

use crate::calibration::Calibration;
use crate::config::{Config, LedLayout, NightCap};
use crate::fans::{FanSafety, SAFETY_MAX_TEMP, SAFETY_MIN_TEMP};
use crate::position::Position;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Fotogramas por segundo máximos de la RAM y la placa (1–60).
    pub smbus_max_fps: f64,
    /// Zonas que siguen la temperatura de la GPU (parte del nombre).
    pub gpu_zones: Vec<String>,
    /// Escenas favoritas (menú de la bandeja).
    pub tray_profiles: Vec<String>,
    #[serde(default)]
    pub night_cap: Option<NightCap>,
    /// Por id de dispositivo; los valores de serie no se guardan.
    #[serde(default)]
    pub calibration: BTreeMap<String, Calibration>,
    #[serde(default)]
    pub layout: BTreeMap<String, LedLayout>,
    /// Dónde está cada dispositivo. `None`: un cliente anterior a la 3.0, que no lo conoce; se
    /// deja como esté.
    #[serde(default)]
    pub position: Option<BTreeMap<String, Position>>,
    #[serde(default)]
    pub fan_safety: FanSafety,
}

impl Settings {
    pub fn of(cfg: &Config) -> Self {
        Self {
            smbus_max_fps: cfg.lighting.smbus_max_fps,
            gpu_zones: cfg.lighting.gpu_zones.clone(),
            tray_profiles: cfg.lighting.tray_profiles.clone(),
            night_cap: cfg.lighting.night_cap.clone(),
            calibration: cfg.calibration.clone(),
            layout: cfg.layout.clone(),
            position: Some(cfg.position.clone()),
            fan_safety: cfg.fans.safety,
        }
        .trimmed()
    }

    /// Sin las entradas que dicen lo mismo que no tenerlas.
    fn trimmed(mut self) -> Self {
        self.calibration.retain(|_, c| *c != Calibration::default());
        self.layout.retain(|_, l| *l != LedLayout::default());
        self
    }

    /// Más estricto que [`Config::validate`]: al guardar no se admite nada que luego solo avise.
    fn check(&self) -> Result<()> {
        if self.gpu_zones.iter().any(|z| z.trim().is_empty()) {
            bail!("hay una zona de GPU sin nombre");
        }
        for (id, l) in &self.layout {
            if let Some(w) = l.warning(id) {
                bail!("{w}");
            }
        }
        for (id, p) in self.position.iter().flatten() {
            if let Some(w) = p.warning(id) {
                bail!("{w}");
            }
        }
        let s = &self.fan_safety;
        for (name, t) in [
            ("CPU", s.cpu),
            ("GPU", s.gpu),
            ("GPU (junction)", s.gpu_junction),
        ] {
            if !(SAFETY_MIN_TEMP..=SAFETY_MAX_TEMP).contains(&t) {
                bail!(
                    "el límite de {name} debe estar entre {SAFETY_MIN_TEMP:.0} y {SAFETY_MAX_TEMP:.0} °C"
                );
            }
        }
        Ok(())
    }
}

/// Cambia un valor conservando los comentarios de su línea.
fn put(t: &mut dyn TableLike, key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    if let Some(old) = t.get_mut(key).and_then(Item::as_value_mut) {
        *value.decor_mut() = old.decor().clone();
        *old = value;
    } else {
        t.insert(key, Item::Value(value));
    }
}

/// La tabla `key` de `parent` (`[key]` o en línea); si falta, se crea.
fn table<'a>(
    parent: &'a mut dyn TableLike,
    key: &str,
    implicit: bool,
) -> Result<&'a mut dyn TableLike> {
    if parent.get(key).is_none_or(Item::is_none) {
        let mut t = Table::new();
        t.set_implicit(implicit);
        parent.insert(key, Item::Table(t));
    }
    match parent.get_mut(key).and_then(Item::as_table_like_mut) {
        Some(t) => Ok(t),
        None => bail!("«{key}» no es una tabla en config.toml"),
    }
}

fn strings(items: &[String]) -> Array {
    items.iter().map(String::as_str).collect()
}

/// Escribe en `parent.key.<id>` lo que cambia entre `old` y `new`.
fn sync_map<T: PartialEq>(
    doc: &mut DocumentMut,
    key: &str,
    old: &BTreeMap<String, T>,
    new: &BTreeMap<String, T>,
    write: impl Fn(&mut dyn TableLike, &T),
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let map = table(doc.as_table_mut(), key, true)?;
    for id in old.keys().filter(|id| !new.contains_key(*id)) {
        map.remove(id);
    }
    for (id, v) in new.iter().filter(|(id, v)| old.get(*id) != Some(v)) {
        write(table(map, id, false)?, v);
    }
    Ok(())
}

/// Pone `new` en el texto de `config.toml`. Devuelve el texto y la configuración que resulta;
/// si algo no es válido, no hay texto que guardar.
pub fn apply(text: &str, new: &Settings) -> Result<(String, Config)> {
    let mut new = new.clone().trimmed();
    new.check()?;
    let old = Settings::of(&Config::parse(text)?);
    let position = new
        .position
        .get_or_insert_with(|| old.position.clone().unwrap_or_default())
        .clone();
    let mut doc: DocumentMut = text.parse()?;

    let light_changed = old.smbus_max_fps != new.smbus_max_fps
        || old.gpu_zones != new.gpu_zones
        || old.tray_profiles != new.tray_profiles
        || old.night_cap != new.night_cap;
    if light_changed {
        let light = table(doc.as_table_mut(), "lighting", false)?;
        if old.smbus_max_fps != new.smbus_max_fps {
            put(light, "smbus_max_fps", new.smbus_max_fps);
        }
        if old.gpu_zones != new.gpu_zones {
            put(light, "gpu_zones", strings(&new.gpu_zones));
        }
        if old.tray_profiles != new.tray_profiles {
            let mut list = strings(&new.tray_profiles);
            for v in list.iter_mut() {
                v.decor_mut().set_prefix("\n    ");
            }
            if !list.is_empty() {
                list.set_trailing_comma(true);
                list.set_trailing("\n");
            }
            put(light, "tray_profiles", list);
        }
        if old.night_cap != new.night_cap {
            match &new.night_cap {
                None => {
                    light.remove("night_cap");
                }
                Some(cap) => {
                    let t = table(light, "night_cap", false)?;
                    put(t, "range", cap.range.as_str());
                    put(t, "max_brightness", i64::from(cap.max_brightness));
                }
            }
        }
    }
    sync_map(
        &mut doc,
        "calibration",
        &old.calibration,
        &new.calibration,
        |t, c| {
            put(t, "gamma", c.gamma);
            put(t, "white", c.white.as_str());
            put(t, "max_brightness", i64::from(c.max_brightness));
        },
    )?;
    sync_map(&mut doc, "layout", &old.layout, &new.layout, |t, l| {
        put(t, "start", l.start as i64);
        put(t, "reverse", l.reverse);
        match l.sides {
            Some(s) => put(t, "sides", s.iter().map(|n| *n as i64).collect::<Array>()),
            None => {
                t.remove("sides");
            }
        }
    })?;
    let was = old.position.clone().unwrap_or_default();
    sync_map(&mut doc, "position", &was, &position, |t, p| {
        for (key, v) in [("x", p.x), ("y", p.y), ("w", p.w), ("h", p.h)] {
            put(t, key, f64::from(v));
        }
        if p.turn == 0 {
            t.remove("turn");
        } else {
            put(t, "turn", i64::from(p.turn));
        }
    })?;
    if old.fan_safety != new.fan_safety {
        let fans = table(doc.as_table_mut(), "fans", false)?;
        let t = table(fans, "safety", false)?;
        put(t, "cpu", new.fan_safety.cpu);
        put(t, "gpu", new.fan_safety.gpu);
        put(t, "gpu_junction", new.fan_safety.gpu_junction);
    }

    let out = doc.to_string();
    let cfg = Config::parse(&out)?;
    // Que lo escrito se lea igual: si no, mejor no tocar el archivo.
    if Settings::of(&cfg) != new {
        bail!("config.toml tiene un formato que no se puede cambiar desde aquí");
    }
    Ok((out, cfg))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const TEXT: &str = r##"# Mi configuración
[lighting]
# la RAM no puede más
smbus_max_fps = 10.0 # probado
gpu_zones = ["header 2"]

[remote]
ssh_user = "yo"

# orden comprobado a ojo
[layout."mousemat:demo"]
start = 12 # arriba
reverse = true
sides = [6, 3, 7, 3]

[[rules]]
scene = "BeamNG"
[rules.when]
kind = "outgauge_active"
"##;

    fn current(text: &str) -> Settings {
        Settings::of(&Config::parse(text).unwrap())
    }

    #[test]
    fn no_changes_leave_the_text_untouched() {
        let (out, _) = apply(TEXT, &current(TEXT)).unwrap();
        assert_eq!(out, TEXT);
        assert_eq!(apply("", &current("")).unwrap().0, "");
    }

    #[test]
    fn changes_keep_comments_and_the_rest() {
        let mut s = current(TEXT);
        s.smbus_max_fps = 15.0;
        s.night_cap = Some(NightCap {
            range: "23:00-07:00".into(),
            max_brightness: 30,
        });
        s.calibration.insert(
            "keyboard:demo".into(),
            Calibration {
                gamma: 1.8,
                ..Default::default()
            },
        );
        s.layout.get_mut("mousemat:demo").unwrap().start = 4;
        s.fan_safety.gpu = 95.0;
        s.tray_profiles = vec!["Fuego".into(), "Aurora Polare".into()];
        let (out, cfg) = apply(TEXT, &s).unwrap();
        assert_eq!(Settings::of(&cfg), s);
        for keep in [
            "# Mi configuración",
            "# la RAM no puede más",
            "smbus_max_fps = 15.0 # probado",
            "ssh_user = \"yo\"",
            "# orden comprobado a ojo",
            "start = 4 # arriba",
            "[[rules]]",
        ] {
            assert!(out.contains(keep), "falta «{keep}» en:\n{out}");
        }
        assert_eq!(cfg.rules.len(), 1);
        // Deshacerlo todo vuelve a los ajustes de antes.
        let (back, cfg) = apply(&out, &current(TEXT)).unwrap();
        assert_eq!(Settings::of(&cfg), current(TEXT));
        assert!(!back.contains("night_cap") && !back.contains("keyboard:demo"));
    }

    #[test]
    fn works_on_an_empty_file_and_inline_tables() {
        let mut s = current("");
        s.night_cap = Some(NightCap {
            range: "22:00-06:00".into(),
            max_brightness: 20,
        });
        s.layout.insert(
            "strip:demo".into(),
            LedLayout {
                start: 3,
                ..Default::default()
            },
        );
        assert_eq!(Settings::of(&apply("", &s).unwrap().1), s);

        let inline = "[lighting]\nnight_cap = { range = \"22:00-06:00\", max_brightness = 20 }\n";
        let mut s = current(inline);
        s.night_cap.as_mut().unwrap().max_brightness = 50;
        let (out, cfg) = apply(inline, &s).unwrap();
        assert_eq!(cfg.lighting.night_cap.unwrap().max_brightness, 50);
        assert!(out.contains("night_cap = {"), "{out}");
    }

    #[test]
    fn invalid_settings_are_rejected() {
        type Change = fn(&mut Settings);
        let bad: [(&str, Change); 7] = [
            ("fps", |s| s.smbus_max_fps = 0.0),
            ("zona", |s| s.gpu_zones.push("  ".into())),
            ("franja", |s| {
                s.night_cap = Some(NightCap {
                    range: "25:00".into(),
                    max_brightness: 10,
                })
            }),
            ("gamma", |s| {
                s.calibration.insert(
                    "a".into(),
                    Calibration {
                        gamma: 9.0,
                        ..Default::default()
                    },
                );
            }),
            ("inicio", |s| {
                s.layout.get_mut("mousemat:demo").unwrap().start = 19
            }),
            ("límite", |s| s.fan_safety.cpu = 200.0),
            ("sin número", |s| s.fan_safety.gpu = f64::NAN),
        ];
        for (name, change) in bad {
            let mut s = current(TEXT);
            change(&mut s);
            assert!(apply(TEXT, &s).is_err(), "{name}");
        }
    }

    #[test]
    fn positions_are_saved_and_older_clients_do_not_erase_them() {
        let mut s = Settings::of(&Config::parse(TEXT).unwrap());
        let at = |x| Position {
            x,
            y: 0.0,
            w: 30.0,
            h: 12.5,
            turn: 90,
        };
        s.position = Some([("kb:0".to_string(), at(1.5))].into());
        let (text, cfg) = apply(TEXT, &s).unwrap();
        assert!(text.contains("# la RAM no puede más"), "{text}");
        assert_eq!(cfg.position["kb:0"], at(1.5));
        // Un cliente que no sabe de sitios cambia otra cosa.
        s.position = None;
        s.smbus_max_fps = 12.0;
        let (text, cfg) = apply(&text, &s).unwrap();
        assert_eq!(cfg.position["kb:0"], at(1.5));
        s.position = Some(BTreeMap::new());
        assert!(apply(&text, &s).unwrap().1.position.is_empty());
        s.position = Some([("kb:0".to_string(), Position { w: 0.0, ..at(1.0) })].into());
        assert!(apply(&text, &s).is_err());
    }
}
