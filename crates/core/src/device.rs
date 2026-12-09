//! Identidad estable de los dispositivos RGB.
//!
//! OpenRGB numera los dispositivos por orden de detección, y ese orden cambia si un USB se
//! desconecta o tarda en aparecer. [`DeviceId`] identifica un dispositivo entre reinicios:
//!
//! - Con número de serie: `tipo:nombre:sn-<serie>`.
//! - En I²C/SMBus (RAM, placa): `tipo:nombre:i2c-<dirección>` (el `/dev/i2c-N` cambia entre
//!   arranques; la dirección no).
//! - Sin serie (p. ej. el teclado HyperX): `tipo:nombre:<n>`, donde `n` cuenta los dispositivos
//!   anteriores con el mismo tipo y nombre.
//!
//! La [`layout_signature`] incluye además la ubicación completa (`/dev/hidrawN`), que sí cambia
//! al reconectar un USB: así se detecta una reconexión aunque el número de dispositivos sea el
//! mismo.

use std::fmt;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::effects::{DeviceKind, DeviceLayout};

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub String);

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl DeviceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn kind_slug(kind: DeviceKind) -> String {
    // El nombre serializado del enum (snake_case) es estable.
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "other".into())
}

/// Dirección I²C de una ubicación de OpenRGB («…, address 0x58» → «0x58»).
fn i2c_address(location: &str) -> Option<String> {
    let l = location.trim();
    if !l.starts_with("I2C:") {
        return None;
    }
    let addr = l.rsplit("address").next()?.trim();
    addr.starts_with("0x").then(|| addr.to_lowercase())
}

/// Calcula el id estable. `ordinal` es cuántos dispositivos con el mismo tipo y nombre
/// aparecieron antes en la lista (solo se usa si no hay serie ni dirección I²C).
pub fn device_id(
    kind: DeviceKind,
    name: &str,
    serial: &str,
    location: &str,
    ordinal: usize,
) -> DeviceId {
    let base = format!("{}:{}", kind_slug(kind), slug(name));
    let serial = serial.trim();
    let tail = if !serial.is_empty() {
        format!("sn-{}", slug(serial))
    } else if let Some(addr) = i2c_address(location) {
        format!("i2c-{addr}")
    } else {
        ordinal.to_string()
    };
    DeviceId(format!("{base}:{tail}"))
}

/// Asigna ids a una lista en orden de OpenRGB: `(tipo, nombre, serie, ubicación)`.
pub fn assign_ids<'a>(
    devices: impl IntoIterator<Item = (DeviceKind, &'a str, &'a str, &'a str)>,
) -> Vec<DeviceId> {
    let mut seen: Vec<(DeviceKind, String)> = Vec::new();
    devices
        .into_iter()
        .map(|(kind, name, serial, location)| {
            let ordinal = seen.iter().filter(|(k, n)| *k == kind && n == name).count();
            seen.push((kind, name.to_string()));
            device_id(kind, name, serial, location, ordinal)
        })
        .collect()
}

/// Rellena `kind_index` y `kind_count`: posición entre los del mismo tipo, en orden de id.
/// Para la RAM el id lleva la dirección I²C, así que el orden de las columnas no depende de
/// cómo los detecte OpenRGB.
pub fn set_kind_positions(devices: &mut [DeviceLayout]) {
    let mut kinds: Vec<DeviceKind> = devices.iter().map(|d| d.kind).collect();
    kinds.dedup();
    for kind in kinds {
        let mut same: Vec<usize> = (0..devices.len())
            .filter(|&i| devices[i].kind == kind)
            .collect();
        same.sort_by(|&a, &b| devices[a].id.cmp(&devices[b].id));
        let count = same.len();
        for (pos, i) in same.into_iter().enumerate() {
            devices[i].kind_index = pos;
            devices[i].kind_count = count;
        }
    }
}

/// Huella de la lista de dispositivos: cambia si aparece, desaparece o se reconecta alguno
/// (la ubicación `/dev/hidrawN` de un USB cambia al reconectarlo) o si cambia su nº de LEDs.
pub fn layout_signature(devices: &[DeviceLayout]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    devices.len().hash(&mut h);
    for d in devices {
        d.id.hash(&mut h);
        d.location.hash(&mut h);
        d.leds.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const RAM: &str = "Corsair Vengeance RGB Pro DDR4";
    fn ram_loc(addr: &str, bus: u8) -> String {
        format!("I2C: SMBus PIIX4 adapter port 0 at 0b00 (/dev/i2c-{bus}), address {addr}")
    }

    #[test]
    fn ram_sticks_get_distinct_ids_stable_across_bus_numbers() {
        let a = device_id(DeviceKind::Dram, RAM, "", &ram_loc("0x58", 9), 0);
        let b = device_id(DeviceKind::Dram, RAM, "", &ram_loc("0x59", 9), 1);
        assert_eq!(a.as_str(), "dram:corsair-vengeance-rgb-pro-ddr4:i2c-0x58");
        assert_ne!(a, b);
        // Otro arranque: el bus pasa a i2c-7 y el orden cambia; el id no.
        assert_eq!(
            a,
            device_id(DeviceKind::Dram, RAM, "", &ram_loc("0x58", 7), 3)
        );
    }

    #[test]
    fn serial_wins_and_is_trimmed() {
        let id = device_id(
            DeviceKind::Mousemat,
            "Razer Firefly V2",
            "SN0000DEMO001       ",
            "HID: /dev/hidraw8",
            0,
        );
        assert_eq!(id.as_str(), "mousemat:razer-firefly-v2:sn-sn0000demo001");
        let moved = device_id(
            DeviceKind::Mousemat,
            "Razer Firefly V2",
            "SN0000DEMO001",
            "HID: /dev/hidraw2",
            0,
        );
        assert_eq!(id, moved);
    }

    #[test]
    fn no_serial_uses_ordinal_among_same_name() {
        let ids = assign_ids([
            (
                DeviceKind::Keyboard,
                "HyperX Alloy Origins 65 (HP)",
                "",
                "HID: /dev/hidraw0",
            ),
            (
                DeviceKind::Keyboard,
                "HyperX Alloy Origins 65 (HP)",
                "",
                "HID: /dev/hidraw4",
            ),
            (DeviceKind::Mouse, "Otro", "", "HID: /dev/hidraw5"),
        ]);
        assert_eq!(ids[0].as_str(), "keyboard:hyperx-alloy-origins-65-hp:0");
        assert_eq!(ids[1].as_str(), "keyboard:hyperx-alloy-origins-65-hp:1");
        assert_eq!(ids[2].as_str(), "mouse:otro:0");
    }

    fn layout(id: &str, location: &str, leds: usize) -> DeviceLayout {
        DeviceLayout {
            id: DeviceId(id.into()),
            location: location.into(),
            leds,
            ..Default::default()
        }
    }

    #[test]
    fn layout_signature_changes_on_reconnect() {
        let before = [
            layout("dram:x:i2c-0x58", "I2C: … address 0x58", 10),
            layout("keyboard:hyperx:0", "HID: /dev/hidraw0", 77),
        ];
        let mut after = before.clone();
        // Mismo número de dispositivos, pero el teclado volvió con otro hidraw.
        after[1].location = "HID: /dev/hidraw9".into();
        assert_ne!(layout_signature(&before), layout_signature(&after));
        assert_eq!(layout_signature(&before), layout_signature(&before.clone()));
        // Cambiar el nº de LEDs también cuenta.
        let mut leds = before.clone();
        leds[0].leds = 8;
        assert_ne!(layout_signature(&before), layout_signature(&leds));
    }

    #[test]
    fn device_id_serializes_as_plain_string() {
        let id = DeviceId("dram:x:i2c-0x58".into());
        assert_eq!(serde_json::to_string(&id).unwrap(), r#""dram:x:i2c-0x58""#);
    }

    #[test]
    fn kind_positions_follow_id_order() {
        let mut d = vec![
            DeviceLayout {
                kind: DeviceKind::Dram,
                id: DeviceId("dram:r:i2c-0x5a".into()),
                ..Default::default()
            },
            DeviceLayout {
                kind: DeviceKind::Keyboard,
                id: DeviceId("keyboard:k:0".into()),
                ..Default::default()
            },
            DeviceLayout {
                kind: DeviceKind::Dram,
                id: DeviceId("dram:r:i2c-0x58".into()),
                ..Default::default()
            },
        ];
        set_kind_positions(&mut d);
        assert_eq!((d[0].kind_index, d[0].kind_count), (1, 2));
        assert_eq!((d[2].kind_index, d[2].kind_count), (0, 2));
        assert_eq!((d[1].kind_index, d[1].kind_count), (0, 1));
    }
}
