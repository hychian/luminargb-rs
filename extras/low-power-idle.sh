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

# --- 6. Curvas SmartFan en Hardware (NCT6798D) ---
if [ -n "$HWMON" ] && [ -d "$HWMON" ]; then

    # fan2: curva SmartFan 5 puntos (sensor CPU PECI, temp_sel=8)
    echo 1     > "${HWMON}/pwm2_auto_point1_pwm" 2>/dev/null || true
    echo 20000 > "${HWMON}/pwm2_auto_point1_temp" 2>/dev/null || true
    echo 100   > "${HWMON}/pwm2_auto_point2_pwm" 2>/dev/null || true
    echo 50000 > "${HWMON}/pwm2_auto_point2_temp" 2>/dev/null || true
    echo 160   > "${HWMON}/pwm2_auto_point3_pwm" 2>/dev/null || true
    echo 65000 > "${HWMON}/pwm2_auto_point3_temp" 2>/dev/null || true
    echo 220   > "${HWMON}/pwm2_auto_point4_pwm" 2>/dev/null || true
    echo 75000 > "${HWMON}/pwm2_auto_point4_temp" 2>/dev/null || true
    echo 255   > "${HWMON}/pwm2_auto_point5_pwm" 2>/dev/null || true
    echo 85000 > "${HWMON}/pwm2_auto_point5_temp" 2>/dev/null || true
    echo 5     > "${HWMON}/pwm2_enable" 2>/dev/null || true

    # fan5: curva SmartFan silenciosa (~780 RPM en reposo, en lugar de 100% fijo)
    echo 76    > "${HWMON}/pwm5_auto_point1_pwm" 2>/dev/null || true
    echo 20000 > "${HWMON}/pwm5_auto_point1_temp" 2>/dev/null || true
    echo 100   > "${HWMON}/pwm5_auto_point2_pwm" 2>/dev/null || true
    echo 50000 > "${HWMON}/pwm5_auto_point2_temp" 2>/dev/null || true
    echo 160   > "${HWMON}/pwm5_auto_point3_pwm" 2>/dev/null || true
    echo 65000 > "${HWMON}/pwm5_auto_point3_temp" 2>/dev/null || true
    echo 220   > "${HWMON}/pwm5_auto_point4_pwm" 2>/dev/null || true
    echo 75000 > "${HWMON}/pwm5_auto_point4_temp" 2>/dev/null || true
    echo 255   > "${HWMON}/pwm5_auto_point5_pwm" 2>/dev/null || true
    echo 85000 > "${HWMON}/pwm5_auto_point5_temp" 2>/dev/null || true
    echo 5     > "${HWMON}/pwm5_enable" 2>/dev/null || true
fi

exit 0
