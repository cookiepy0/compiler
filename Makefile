SHELL := /bin/bash
VER := 4.8-stable
WORK := work
ROOT := $(CURDIR)

.PHONY: all
all:
	@set -euo pipefail; \
	echo "==> Installing build dependencies"; \
	sudo env DEBIAN_FRONTEND=noninteractive apt-get update -qq; \
	sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
	  build-essential python3 python3-pip scons pkg-config \
	  libx11-dev libxcursor-dev libxinerama-dev libxi-dev libxrandr-dev \
	  libxrender-dev libgl1-mesa-dev libglu1-mesa-dev libegl1-mesa-dev \
	  libvulkan-dev libfontconfig1-dev libdbus-1-dev libudev-dev \
	  libasound2-dev libpulse-dev; \
	rm -rf "$(ROOT)/$(WORK)" "$(ROOT)/build"; mkdir -p "$(ROOT)/$(WORK)" "$(ROOT)/build"; \
	echo "==> Downloading Godot $(VER) source"; \
	curl -fsSL --retry 3 -o "$(ROOT)/godot-src.tar.xz" \
	  "https://github.com/godotengine/godot/releases/download/$(VER)/godot-$(VER).tar.xz"; \
	tar -xJf "$(ROOT)/godot-src.tar.xz" -C "$(ROOT)/$(WORK)" --strip-components=1; \
	rm -f "$(ROOT)/godot-src.tar.xz"; \
	echo "==> Patching for Core 2 (no SSE4.2)"; \
	python3 "$(ROOT)/patch_godot.py" "$(ROOT)/$(WORK)"; \
	echo "==> Building template_release"; \
	cd "$(ROOT)/$(WORK)" && env -u CXX -u CC scons -j"$$(nproc)" \
	  platform=linuxbsd target=template_release arch=x86_64 \
	  production=yes lto=none optimize=speed debug_symbols=no \
	  use_static_cpp=yes disable_path_overrides=no \
	  x11=yes wayland=no speechd=no dbus=no fontconfig=yes \
	  alsa=yes pulseaudio=yes udev=yes accesskit=no disable_xr=yes \
	  module_raycast_enabled=no module_fbx_enabled=no module_gltf_enabled=no \
	  module_vhacd_enabled=no module_webrtc_enabled=no module_upnp_enabled=no \
	  module_camera_enabled=no; \
	BIN="$$(find "$(ROOT)/$(WORK)/bin" -maxdepth 1 -type f -name '*template_release*x86_64' | head -1)"; \
	test -n "$$BIN"; \
	install -m 755 "$$BIN" "$(ROOT)/build/godot"; \
	ls -lh "$(ROOT)/build/godot"; \
	file "$(ROOT)/build/godot"
