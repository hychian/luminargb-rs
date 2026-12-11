//! Dispositivos sueltos: apagarlos y su brillo propio.

use lumina_core::device::DeviceId;
use lumina_core::effects::DeviceLayout;

/// Comprueba que el dispositivo está conectado ahora.
pub fn check_device(devices: &[DeviceLayout], id: &DeviceId) -> Result<(), String> {
    if devices.iter().any(|d| &d.id == id) {
        Ok(())
    } else {
        Err(format!("dispositivo desconocido: {id}"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn set_device_unknown_id_errors() {
        let devs = vec![DeviceLayout {
            id: DeviceId("kb:test:0".into()),
            leds: 3,
            ..Default::default()
        }];
        assert!(check_device(&devs, &DeviceId("kb:test:0".into())).is_ok());
        let e = check_device(&devs, &DeviceId("mat:test:9".into())).unwrap_err();
        assert!(e.contains("dispositivo desconocido"), "{e}");
    }
}
