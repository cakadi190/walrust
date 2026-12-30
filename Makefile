# Builds Walrust for Debian and Ubuntu. `make help` lists the targets.
# Windows is built with cargo and scripts/package.ps1, as described in the README.

VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
MACHINE := $(shell uname -m)
DEB_ARCH := $(shell dpkg --print-architecture 2>/dev/null || echo amd64)
MAINTAINER ?= Walrust contributors <noreply@github.com>

CARGO ?= cargo
TARGET_DIR ?= target
BINARY := $(TARGET_DIR)/release/walrust

# For a build to try, not to give away: make deb FAST=1. Thin LTO and split code generation
# share the last step between cores, here half of them. The program gets larger.
ifdef FAST
export CARGO_BUILD_JOBS ?= $(shell expr $$(nproc) / 2)
export CARGO_PROFILE_RELEASE_LTO := thin
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS := 16
endif
DIST := dist
PACK := $(TARGET_DIR)/package
TOOLS := $(TARGET_DIR)/tools

PREFIX ?= /usr/local
DESTDIR ?=

# A further build of the same version, given as BUILD=2, is newer to apt too.
PACKAGE_VERSION := $(VERSION)$(if $(BUILD),-$(BUILD))
# Without the version, so that links to the newest release stay the same.
DEB := $(DIST)/walrust-linux-$(DEB_ARCH).deb
APPIMAGE := $(DIST)/walrust-linux-$(MACHINE).AppImage

# Pinned, and checked before it is run.
APPIMAGETOOL_VERSION := 1.9.1
APPIMAGETOOL := $(TOOLS)/appimagetool-$(APPIMAGETOOL_VERSION)-$(MACHINE).AppImage
APPIMAGETOOL_SHA256_x86_64 := ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
APPIMAGETOOL_SHA256_aarch64 := f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158

.PHONY: help deps build run demo test lint install uninstall deb appimage package clean $(BINARY)

help:
	@echo "Walrust $(VERSION)"
	@echo
	@echo "  make deps       install what building and running need (uses sudo apt)"
	@echo "  make build      release build"
	@echo "  make run        run it"
	@echo "  make demo       run it with made-up chats, no account or network"
	@echo "  make test       all tests"
	@echo "  make lint       formatting and clippy"
	@echo "  make deb        $(DEB)"
	@echo "  make appimage   $(APPIMAGE)"
	@echo "  make package    both, with checksums"
	@echo "  make install    into PREFIX=$(PREFIX) (DESTDIR is honoured)"
	@echo "  make uninstall  remove what install put there"
	@echo "  make clean      remove build results"

deps:
	sudo apt-get update
	sudo apt-get install -y build-essential g++ pkg-config python3 curl file \
		ffmpeg poppler-utils fonts-noto-color-emoji
	@command -v $(CARGO) >/dev/null || echo "Rust 1.95 or newer is needed: https://rustup.rs"

# Cargo knows itself whether anything changed.
$(BINARY):
	$(CARGO) build --release --locked --bin walrust

build: $(BINARY)

run: $(BINARY)
	$(BINARY)

demo: $(BINARY)
	$(BINARY) --demo

test:
	$(CARGO) test --locked

lint:
	$(CARGO) fmt --all --check
	$(CARGO) clippy --locked --all-targets -- -D warnings

install: $(BINARY)
	install -Dm755 $(BINARY) $(DESTDIR)$(PREFIX)/bin/walrust
	install -Dm644 packaging/linux/walrust.desktop $(DESTDIR)$(PREFIX)/share/applications/walrust.desktop
	install -Dm644 assets/logo.png $(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/walrust.png
	install -Dm644 assets/logo.svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/walrust.svg
	install -Dm644 LICENSE $(DESTDIR)$(PREFIX)/share/doc/walrust/copyright
	install -Dm644 README.md $(DESTDIR)$(PREFIX)/share/doc/walrust/README.md

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/walrust
	rm -f $(DESTDIR)$(PREFIX)/share/applications/walrust.desktop
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/walrust.png
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/walrust.svg
	rm -rf $(DESTDIR)$(PREFIX)/share/doc/walrust

$(PACK)/THIRD-PARTY-LICENSES.txt: Cargo.lock scripts/licenses.py
	@mkdir -p $(@D)
	python3 scripts/licenses.py $@ $(MACHINE)-unknown-linux-gnu

deb: $(BINARY) $(PACK)/THIRD-PARTY-LICENSES.txt
	rm -rf $(PACK)/deb
	$(MAKE) --no-print-directory install PREFIX=/usr DESTDIR=$(abspath $(PACK)/deb)
	install -Dm644 $(PACK)/THIRD-PARTY-LICENSES.txt $(PACK)/deb/usr/share/doc/walrust/THIRD-PARTY-LICENSES.txt
	mkdir -p $(PACK)/deb/DEBIAN $(DIST)
	@# The newest glibc symbol the program asks for is the oldest glibc it starts with.
	glibc=$$(objdump -T $(BINARY) | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -n1 | cut -d_ -f2); \
	size=$$(du -sk $(PACK)/deb/usr | cut -f1); \
	sed -e 's/@VERSION@/$(PACKAGE_VERSION)/' -e 's/@ARCH@/$(DEB_ARCH)/' \
		-e "s/@GLIBC@/$$glibc/" -e "s/@SIZE@/$$size/" \
		-e 's/@MAINTAINER@/$(MAINTAINER)/' \
		packaging/linux/control.in > $(PACK)/deb/DEBIAN/control
	install -m755 packaging/linux/postinst $(PACK)/deb/DEBIAN/postinst
	dpkg-deb --root-owner-group --build $(PACK)/deb $(DEB)

$(APPIMAGETOOL):
	@mkdir -p $(@D)
	curl -fL --proto '=https' -o $@.part \
		https://github.com/AppImage/appimagetool/releases/download/$(APPIMAGETOOL_VERSION)/appimagetool-$(MACHINE).AppImage
	echo "$(APPIMAGETOOL_SHA256_$(MACHINE))  $@.part" | sha256sum -c -
	chmod +x $@.part
	mv $@.part $@

appimage: $(BINARY) $(PACK)/THIRD-PARTY-LICENSES.txt $(APPIMAGETOOL)
	rm -rf $(PACK)/AppDir
	$(MAKE) --no-print-directory install PREFIX=/usr DESTDIR=$(abspath $(PACK)/AppDir)
	install -Dm644 $(PACK)/THIRD-PARTY-LICENSES.txt $(PACK)/AppDir/usr/share/doc/walrust/THIRD-PARTY-LICENSES.txt
	cp packaging/linux/walrust.desktop assets/logo.svg $(PACK)/AppDir/
	mv $(PACK)/AppDir/logo.svg $(PACK)/AppDir/walrust.svg
	cp assets/logo.png $(PACK)/AppDir/.DirIcon
	ln -s usr/bin/walrust $(PACK)/AppDir/AppRun
	mkdir -p $(DIST)
	ARCH=$(MACHINE) $(APPIMAGETOOL) --appimage-extract-and-run --no-appstream $(PACK)/AppDir $(APPIMAGE)

package: deb appimage
	cd $(DIST) && for f in $(notdir $(DEB)) $(notdir $(APPIMAGE)); do sha256sum $$f > $$f.sha256; done
	@ls -lh $(DEB) $(APPIMAGE)

clean:
	$(CARGO) clean
	rm -rf $(DIST)
