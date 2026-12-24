import configparser
import subprocess
import os

INI_PATHS = ["/boot/firmware/wifi_networks.ini", "/boot/wifi_networks.ini"]
PREFIX = "aaw-wan-"

def get_ini_path():
    for p in INI_PATHS:
        if os.path.exists(p):
            return p
    return "/boot/firmware/wifi_networks.ini"

def get_existing_profiles():
    res = subprocess.run(["nmcli", "-t", "-f", "NAME", "connection", "show"], capture_output=True, text=True)
    return [line.strip() for line in res.stdout.splitlines() if line.startswith(PREFIX)]

def main():
    ini_path = get_ini_path()
    if not os.path.exists(ini_path):
        print(f"[WIFI-INI] Geen {ini_path} gevonden.")
        return

    cfg = configparser.ConfigParser()
    cfg.read(ini_path)
    desired_profiles = set()

    for section in cfg.sections():
        active = cfg[section].get("active", "yes").strip().lower()
        ssid = cfg[section].get("ssid", "").strip()
        psk = cfg[section].get("psk", "").strip()
        priority = cfg[section].get("priority", "10").strip()
        static_ip = cfg[section].get("static_ip", "").strip()
        gateway = cfg[section].get("gateway", "").strip()
        dns = cfg[section].get("dns", "8.8.8.8").strip()

        if active in ("no", "false", "0") or not ssid:
            continue

        con_name = f"{PREFIX}{section}"
        desired_profiles.add(con_name)

        subprocess.run(["nmcli", "connection", "delete", con_name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        cmd = [
            "nmcli", "connection", "add",
            "type", "wifi",
            "ifname", "wlan1",
            "con-name", con_name,
            "ssid", ssid,
            "connection.autoconnect", "yes",
            "connection.autoconnect-priority", priority
        ]
        if psk:
            cmd += ["wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.psk", psk]

        if static_ip:
            cmd += ["ipv4.method", "manual", "ipv4.addresses", static_ip]
            if gateway:
                cmd += ["ipv4.gateway", gateway]
            if dns:
                cmd += ["ipv4.dns", dns]
        else:
            cmd += ["ipv4.method", "auto"]

        subprocess.run(cmd, check=False)
        print(f"[WIFI-INI] Profiel '{con_name}' geladen (IP: {static_ip or 'DHCP'}).")

    for old_con in get_existing_profiles():
        if old_con not in desired_profiles:
            subprocess.run(["nmcli", "connection", "delete", old_con], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    subprocess.run(["nmcli", "device", "wifi", "rescan", "ifname", "wlan1"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

if __name__ == "__main__":
    main()
