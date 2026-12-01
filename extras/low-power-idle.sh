#!/bin/bash
# low-power-idle.sh — Bazzite Ryzen 9 5950X / ROG STRIX X570-E
# Aplicado en cada boot para mantener bajo consumo y silencio en reposo

# Detección dinámica del chip NCT6798 (el número de hwmon varía entre arranques)
HWMON=$(ls -d /sys/devices/platform/nct6775.656/hwmon/hwmon* 2>/dev/null | head -n 1)

# --- 1. PCIe ASPM ---
echo powersave > /sys/module/pcie_aspm/parameters/policy 2>/dev/null || true

# --- 2. SATA ALPM ---
for h in /sys/class/scsi_host/host*/link_power_management_policy; do
    echo med_power_with_dipm > "$h" 2>/dev/null || true
done

# --- 3. HDD spindown (20 min) ---
/usr/bin/hdparm -S 240 /dev/sdb /dev/sdc 2>/dev/null || true

# --- 4. EPP balance_power en todos los CPUs ---
for cpu in /sys/devices/system/cpu/cpu*/cpufreq/energy_performance_preference; do
    echo balance_power > "$cpu" 2>/dev/null || true
done

# --- 5. Kernel Sysctl (Swap, NMI Watchdog, Flush) ---
echo 10 > /proc/sys/vm/swappiness
echo 0 > /proc/sys/kernel/nmi_watchdog 2>/dev/null || true
echo 1500 > /proc/sys/vm/dirty_writeback_centisecs 2>/dev/null || true

# --- 6. Ventiladores (NCT6798): perfil "Equilibrado" de LuminaRGB hasta que inicie la sesión ---
# Puntos (°C → %): 30→30, 45→40, 60→60, 72→85, 82→100. fan5 (posible bomba) nunca baja de 60 %.
# Después, LuminaRGB aplica el perfil elegido (config: ~/.config/luminargb/config.toml).
curve() {  # canal  pwm1 pwm2 pwm3 pwm4 pwm5
    local n=$1; shift
    local temps=(30000 45000 60000 72000 82000) k=1
    for pwm in "$@"; do
        echo "${temps[$((k-1))]}" > "${HWMON}/pwm${n}_auto_point${k}_temp" 2>/dev/null || true
        echo "$pwm"               > "${HWMON}/pwm${n}_auto_point${k}_pwm"  2>/dev/null || true
        k=$((k+1))
    done
    echo 5 > "${HWMON}/pwm${n}_enable" 2>/dev/null || true
}
if [ -n "$HWMON" ] && [ -d "$HWMON" ]; then
    curve 2  77 102 153 217 255   # CPU
    curve 4  77 102 153 217 255   # chasis
    curve 5 153 153 153 217 255   # bomba / AIO (mínimo 60 %)
fi

exit 0
