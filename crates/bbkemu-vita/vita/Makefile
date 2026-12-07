# BBKEmu Vita — link the Rust staticlib into a Vita ELF and pack a VPK.
#
# NOTE ON SPACES: this repo may live under a path containing blanks
# (e.g. ".../My Projects/..."). GNU make splits prerequisites and path
# functions on spaces, so NO path logic happens in make:
#   - RUST_LIB is passed in quoted by scripts/build-vita.sh (or your shell);
#   - the staticlib is not a prerequisite; the recipe existence-checks it.
#
# Usage:
#   export VITASDK=$HOME/vitasdk; export PATH=$VITASDK/bin:$PATH
#   RUST_LIB='/path/to/libbbkemu_vita.a' make          # eboot.bin
#   RUST_LIB='/path/to/libbbkemu_vita.a' make vpk      # BBKEmu-Vita-v0.80.vpk

TITLE    := BBKEmu
TITLE_ID := BBKE00001
APP_VER  := 00.80
RELEASE_VER ?= v$(shell echo "$(APP_VER)" | awk -F. '{printf "%d.%s", $$1+0, $$2}')
VPK_NAME ?= BBKEmu-Vita-$(RELEASE_VER).vpk

VITASDK ?= $(HOME)/vitasdk
PREFIX  := $(VITASDK)/arm-vita-eabi
BINDIR  := $(VITASDK)/bin
CC      := $(BINDIR)/arm-vita-eabi-gcc

RUST_LIB ?= $(error RUST_LIB not set - pass the libbbkemu_vita.a path)

CFLAGS := -O2 -Wall -Wextra -std=c11 \
          -march=armv7-a -mtune=cortex-a9 -mfpu=neon -mfloat-abi=hard \
          -I"$(PREFIX)/include"

# Rust std pulls pthread-embedded; vita2d drives sceGxm GPU triple buffering;
# sce* stubs resolve the Rust and vita2d FFI imports.
STUBS := -lvita2d -lSceGxm_stub -lSceCommonDialog_stub \
         -lSceDisplay_stub -lSceCtrl_stub -lSceTouch_stub -lSceAudio_stub \
         -lSceAppMgr_stub -lSceSysmem_stub -lSceKernelThreadMgr_stub \
         -lSceIofilemgr_stub -lSceSysmodule_stub -lScePower_stub \
         -lSceProcessmgr_stub -lm

# --gc-sections is deliberately OFF: with `-Wl,-q` LLD treats the Rust
# staticlib's SHF_MERGE|SHF_STRINGS sections as collectable pieces and silently
# drops string constants that are reachable only through the read-only pointer
# tables rustc emits (observed: six of the ten settings labels vanished from
# .rodata, so the panel would have shown stale/garbage text). Linking the full
# staticlib costs ~140 KiB in the ELF and nothing at runtime.
LDFLAGS := -Wl,-q \
           -Wl,-z,common-page-size=4096 -Wl,-z,max-page-size=4096 \
           -Wl,--section-start=.init_array=0x81200000

TARGET := bbkemu
BUILD  := build

.PHONY: all vpk clean FORCE

all: eboot.bin

# FORCE is deliberate: the Rust staticlib cannot be listed as a prerequisite
# because its path may contain spaces, which GNU make splits into separate
# words. Without a forced relink, a Rust-only change leaves the previous
# eboot.bin in place and the console runs stale code under a new version.
$(BUILD)/$(TARGET).elf: main.c abi_check.c FORCE | $(BUILD)
	@case "$(RUST_LIB)" in \
	  /*) lib="$(RUST_LIB)" ;; \
	  *)  lib="$(CURDIR)/$(RUST_LIB)" ;; \
	esac; \
	test -f "$$lib" || { echo "ERROR: $$lib not found - build it first (scripts/build-vita.sh)"; exit 1; }; \
	echo "LINK $$lib"; \
	"$(CC)" $(CFLAGS) $(LDFLAGS) -o $@ main.c abi_check.c "$$lib" $(STUBS) -lpthread -lc

$(TARGET).velf: $(BUILD)/$(TARGET).elf
	"$(BINDIR)/vita-elf-create" $< $@

eboot.bin: $(TARGET).velf
	"$(BINDIR)/vita-make-fself" -s $< $@

ASSETS := assets

vpk: eboot.bin
	@for f in icon0.png pic0.png livearea/contents/bg.png \
	          livearea/contents/startup.png livearea/contents/template.xml; do \
	  test -f "$(ASSETS)/sce_sys/$$f" || { \
	    echo "ERROR: $(ASSETS)/sce_sys/$$f missing - run python3 scripts/gen-vita-assets.py"; exit 1; }; \
	done
	@mkdir -p $(BUILD)/vpk/sce_sys
	"$(BINDIR)/vita-mksfoex" -s TITLE_ID=$(TITLE_ID) -s APP_VER=$(APP_VER) "$(TITLE)" $(BUILD)/vpk/sce_sys/param.sfo
	"$(BINDIR)/vita-pack-vpk" -s $(BUILD)/vpk/sce_sys/param.sfo \
		-b eboot.bin \
		-a $(ASSETS)/sce_sys=sce_sys \
		"$(VPK_NAME)"
	@echo "==> $(VPK_NAME) ready"

$(BUILD):
	mkdir -p $(BUILD)

FORCE:

clean:
	rm -rf $(BUILD) $(TARGET).velf eboot.bin *.vpk
