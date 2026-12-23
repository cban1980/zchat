# Generic Linux build/install for zchat. See packaging/README.md.
#
#   make                       client + bouncer cores (CORE_ARCHES)
#   make install               into $(DESTDIR)$(PREFIX)  (default /usr/local)
#   make PREFIX=~/.local install
#   make CORE_ARCHES=x86_64    only the native core (no cross toolchain needed)
#   make dist                  release tarball in target/dist/
#   make cores-dist            the cores alone (target/dist/zchat-cores-<ver>-linux.tar.gz),
#                              which the distro packages install into /usr/lib/zchat
#   make uninstall

PREFIX      ?= /usr/local
DESTDIR     ?=
BINDIR      ?= $(PREFIX)/bin
LIBDIR      ?= $(PREFIX)/lib
DATADIR     ?= $(PREFIX)/share
CARGO       ?= cargo
CARGO_FLAGS ?= --locked
CORE_ARCHES ?= x86_64 aarch64 armv7
TARGET_DIR  ?= target

APP_ID  := io.github.cban1980.zchat
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
HOST_ARCH := $(shell uname -m | sed 's/^armv7l$$/armv7/;s/^arm64$$/aarch64/')
DIST    := zchat-$(VERSION)-linux-$(HOST_ARCH)

export CARGO_TARGET_DIR := $(TARGET_DIR)

.PHONY: all client cores check install uninstall dist cores-dist clean

all: client cores

client:
	$(CARGO) build --release $(CARGO_FLAGS)

cores:
	CARGO_FLAGS="$(CARGO_FLAGS)" packaging/build-cores.sh $(CORE_ARCHES)

check:
	$(CARGO) test $(CARGO_FLAGS)

install:
	install -Dm755 $(TARGET_DIR)/release/zchat $(DESTDIR)$(BINDIR)/zchat
	@set -e; for a in $(CORE_ARCHES); do \
	  install -Dm755 $(TARGET_DIR)/cores/zchat-core-$$a $(DESTDIR)$(LIBDIR)/zchat/zchat-core-$$a; \
	done
	@if [ -f $(DESTDIR)$(LIBDIR)/zchat/zchat-core-$(HOST_ARCH) ]; then \
	  ln -sfr $(DESTDIR)$(LIBDIR)/zchat/zchat-core-$(HOST_ARCH) $(DESTDIR)$(BINDIR)/zchat-core; \
	fi
	install -Dm644 data/$(APP_ID).desktop $(DESTDIR)$(DATADIR)/applications/$(APP_ID).desktop
	install -Dm644 data/$(APP_ID).metainfo.xml $(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).metainfo.xml
	install -Dm644 data/icons/hicolor/scalable/apps/$(APP_ID).svg \
	  $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg
	install -Dm644 data/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg \
	  $(DESTDIR)$(DATADIR)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	install -Dm644 README.md $(DESTDIR)$(DATADIR)/doc/zchat/README.md
	install -Dm644 -t $(DESTDIR)$(DATADIR)/doc/zchat/docs docs/*.md
	install -Dm644 LICENSE $(DESTDIR)$(DATADIR)/licenses/zchat/LICENSE
	@set -e; for s in data/scripts/*.rb; do \
	  install -Dm644 $$s $(DESTDIR)$(DATADIR)/zchat/scripts/$${s##*/}; \
	done
	@if [ -z "$(DESTDIR)" ]; then \
	  gtk-update-icon-cache -qtf $(DATADIR)/icons/hicolor 2>/dev/null || true; \
	  update-desktop-database -q $(DATADIR)/applications 2>/dev/null || true; \
	fi

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/zchat $(DESTDIR)$(BINDIR)/zchat-core
	rm -rf $(DESTDIR)$(LIBDIR)/zchat $(DESTDIR)$(DATADIR)/zchat $(DESTDIR)$(DATADIR)/doc/zchat
	rm -f $(DESTDIR)$(DATADIR)/licenses/zchat/LICENSE
	rm -f $(DESTDIR)$(DATADIR)/applications/$(APP_ID).desktop
	rm -f $(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).metainfo.xml
	rm -f $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg
	rm -f $(DESTDIR)$(DATADIR)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg

# A relocatable tree: unpack anywhere and run ./install.sh (or bin/zchat).
dist:
	rm -rf $(TARGET_DIR)/dist/$(DIST)
	$(MAKE) install DESTDIR=$(abspath $(TARGET_DIR)/dist/$(DIST)) PREFIX= BINDIR=/bin LIBDIR=/lib DATADIR=/share
	install -m755 packaging/install.sh $(TARGET_DIR)/dist/$(DIST)/install.sh
	tar -C $(TARGET_DIR)/dist -czf $(TARGET_DIR)/dist/$(DIST).tar.gz $(DIST)
	@echo "$(TARGET_DIR)/dist/$(DIST).tar.gz"

# Every core in target/cores (build them first) with a SHA256SUMS, as
# zchat-cores-<ver>/ in zchat-cores-<ver>-linux.tar.gz.
CORES_DIR := zchat-cores-$(VERSION)
cores-dist:
	rm -rf $(TARGET_DIR)/dist/$(CORES_DIR)
	mkdir -p $(TARGET_DIR)/dist/$(CORES_DIR)
	@set -e; for a in $(CORE_ARCHES); do \
	  install -m755 $(TARGET_DIR)/cores/zchat-core-$$a $(TARGET_DIR)/dist/$(CORES_DIR)/; \
	done
	install -m644 LICENSE $(TARGET_DIR)/dist/$(CORES_DIR)/
	cd $(TARGET_DIR)/dist/$(CORES_DIR) && sha256sum zchat-core-* > SHA256SUMS
	tar -C $(TARGET_DIR)/dist --owner=0 --group=0 --sort=name -czf $(TARGET_DIR)/dist/$(CORES_DIR)-linux.tar.gz $(CORES_DIR)
	@echo "$(TARGET_DIR)/dist/$(CORES_DIR)-linux.tar.gz"

clean:
	$(CARGO) clean
