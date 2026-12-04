# Nexus Debian Appliance Packaging

Nexus ships in two bare-metal installation formats sharing the exact same `.deb` package set:

## 1. Build `.deb` Packages
```bash
./packaging/debian/build-deb.sh 0.1.0
```
Outputs to `dist/deb/`:
- `nexus-daemon` — `nexusd` binary, `nexusd.service`, and `/etc/sysctl.d/99-nexus.conf`
- `nexus-cli` — `nexusctl` binary
- `nexus-worker` — standalone remote Edge/GPU worker + `nexus-worker.service`
- `nexus-media` — drop-in `nexus-ffmpeg` offload shim (`/usr/local/libexec/nexus/nexus-ffmpeg`)

## 2. Install on Stock Debian (12/13)
```bash
sudo ./packaging/debian/install-debian.sh ./dist/deb
```
Installs KVM/QEMU, OVMF, LXC, `containerd`, ZFS/LVM2, `fuse3`, applies kernel tuning, and starts `nexusd`.

## 3. Build Turnkey Appliance ISO
On a Debian host with `live-build` installed:
```bash
sudo ./packaging/iso/build-iso.sh
```
Produces `dist/nexus-appliance-<dist>-<arch>.iso` ready to flash onto USB or boot via IPMI/iDRAC.

## 4. Build `.deb` & `.iso` from Arch / Any Linux (Podman or Docker)
Build the Debian Bookworm builder image once:
```bash
podman build -t nexus-builder -f packaging/Containerfile packaging
# (or replace `podman` with `docker`)
```

Build `.deb` packages into `dist/deb/`:
```bash
podman run --rm -v "$PWD:/src" nexus-builder deb 0.1.0
```

Build both `.deb` packages and the bootable appliance ISO into `dist/` (requires `--privileged` for `live-build` chroot/loop mounts):
```bash
podman run --rm --privileged -v "$PWD:/src" nexus-builder iso 0.1.0
```
