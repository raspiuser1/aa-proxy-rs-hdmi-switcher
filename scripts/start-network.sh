#!/bin/bash
/usr/sbin/rfkill unblock wifi || true
/usr/sbin/ip link set wlan0 up
/usr/sbin/ip addr replace 192.168.50.1/24 dev wlan0
