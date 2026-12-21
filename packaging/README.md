# Klyro Debian Appliance Packaging

Klyro ships in two bare-metal installation formats sharing the exact same `.deb` package set:

> **Note on versions:** Releases may contain internal crates and packaged binaries with different version numbers, as unchanged components keep their prior version. As an end user, only the versions of the installed binaries/packages (`klyro-daemon`, `klyro-cli`, `klyro-worker`, `klyro-media`, `klyro-car`) matter — internal crate versions are for development only.

## 1. Build `.deb` Packages
```bash
./packaging/debian/build-deb.sh auto
```
Outputs to `dist/deb/`:
- `klyro-daemon` — `klyrod` binary, `klyrod.service`, and `/etc/sysctl.d/99-klyro.conf`
- `klyro-cli` — `klyroctl` binary
- `klyro-worker` — standalone remote Edge/GPU worker + `klyro-worker.service`
- `klyro-media` — drop-in `klyro-ffmpeg` offload shim (`/usr/local/libexec/klyro/klyro-ffmpeg`)
- `klyro-car` — Raspberry Pi 5 Car Companion with Bluetooth presence auto-lock (`/usr/bin/klyro-car`)

## 2. Install on Stock Debian (12/13)
```bash
sudo ./packaging/debian/install-debian.sh ./dist/deb
```
Installs KVM/QEMU, OVMF, LXC, `containerd`, ZFS/LVM2, `fuse3`, applies kernel tuning, and starts `klyrod`.

## 3. Build Turnkey Appliance ISO
On a Debian host with `live-build` installed:
```bash
sudo ./packaging/iso/build-iso.sh
```
Produces `dist/klyro-appliance-<dist>-<arch>.iso` ready to flash onto USB or boot via IPMI/iDRAC.

## 4. Build `.deb` & `.iso` from Arch / Any Linux (Podman or Docker)
Build the Debian Bookworm builder image once:
```bash
podman build -t klyro-builder -f packaging/Containerfile packaging
# (or replace `podman` with `docker`)
```

Build `.deb` packages into `dist/deb/`:
```bash
podman run --rm -v "$PWD:/src" klyro-builder deb 0.1.0
```

Build both `.deb` packages and the bootable appliance ISO into `dist/` (requires `--privileged` for `live-build` chroot/loop mounts):
```bash
podman run --rm --privileged -v "$PWD:/src" klyro-builder iso 0.1.0
```
