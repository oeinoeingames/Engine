.DEFAULT_GOAL := all

ifeq ($(strip $(DEVKITPRO)),)
$(error Set DEVKITPRO to a devkitPro installation with switch-dev)
endif

ROOT := $(abspath ../..)
ifeq ($(SMOKE),1)
BUILD := build-smoke
TARGET := night-relay-smoke
GAME_INPUT = $(BUILD)/smoke.o
else
ifeq ($(CHECK),1)
BUILD := build-check
TARGET := night-relay-check
else
BUILD := build
TARGET := night-relay
endif
GAME_LIB ?= $(ROOT)/target/aarch64-unknown-none/release/libgame.a
GAME_INPUT := $(GAME_LIB)
endif

ifeq ($(FLAT),1)
override BUILD := $(BUILD)-flat
endif
# WEBP=1 links libwebp, for packages that hold WebP textures.
ifeq ($(WEBP),1)
override BUILD := $(BUILD)-webp
endif
# VIDEO=file.mp4 links the FFmpeg decoder and packs the file into RomFS.
ifneq ($(strip $(VIDEO)),)
override BUILD := $(BUILD)-video
endif

APP_TITLE := Night Relay$(if $(filter 1,$(CHECK)), Check,)
APP_AUTHOR := Night Relay
APP_VERSION := 0.1.0
include $(DEVKITPRO)/libnx/switch_rules

ARCH := -march=armv8-a+crc+crypto -mtune=cortex-a57 -mtp=soft -fPIE
CFLAGS := -std=gnu11 -g -O2 -Wall -Wextra -Werror -ffunction-sections -fdata-sections
CFLAGS += $(ARCH) -D__SWITCH__ -I$(ROOT)/include -I$(LIBNX)/include -I$(PORTLIBS)/include
ifeq ($(FLAT),1)
CFLAGS += -DENGINE_2D_ONLY
endif
LDFLAGS := -specs=$(LIBNX)/switch.specs -g $(ARCH) -Wl,-Map,$(TARGET).map
OFILES := $(BUILD)/main.o $(BUILD)/storage.o $(BUILD)/network.o $(BUILD)/host.o $(BUILD)/graphics.o $(BUILD)/quads.o $(BUILD)/video.o $(BUILD)/ogg.o $(GAME_INPUT) $(ZIG_OBJ)
LIBPATHS := -L$(PORTLIBS)/lib -L$(LIBNX)/lib
LIBS := -ldeko3d -lnx -lm
ifeq ($(WEBP),1)
OFILES += $(BUILD)/webp.o
LIBS := -lwebp $(LIBS)
endif
ifneq ($(strip $(VIDEO)),)
CFLAGS += -DENGINE_VIDEO
# VIDEO_SOFTWARE=1 keeps decoding on the CPU, for comparison.
ifeq ($(VIDEO_SOFTWARE),1)
CFLAGS += -DENGINE_VIDEO_SOFTWARE
BUILD := $(BUILD)-software
endif
OFILES += $(BUILD)/source_ffmpeg.o
LIBS := -lavformat -lavcodec -lswscale -lswresample -lavutil -ldav1d -lbz2 -lz -llzma -lzstd \
    -lmbedtls -lmbedx509 -lmbedcrypto $(LIBS)
endif
LD := $(CC)
ROMFS := $(BUILD)/romfs
NROFLAGS := --icon=$(APP_ICON) --nacp=$(TARGET).nacp --romfsdir=$(ROMFS)
SHADERS := $(addprefix $(ROMFS)/shaders/,ui.vert.dksh ui.frag.dksh quad.vert.dksh quad.frag.dksh)
ifneq ($(FLAT),1)
SHADERS += $(addprefix $(ROMFS)/shaders/,world.vert.dksh world.frag.dksh shadow.vert.dksh shadow.frag.dksh depth.frag.dksh)
endif

.PHONY: all clean sync-assets link-inputs
all: $(TARGET).nro

ifeq ($(CHECK),1)
$(ROMFS)/check:
	@mkdir -p $(ROMFS)
	@echo 1 > $@
$(TARGET).nro: $(ROMFS)/check
endif
$(ROMFS)/NanumGothic-OFL.txt: $(ROOT)/crates/engine/fonts/OFL.txt link-inputs
	@mkdir -p $(@D)
	@cp "$<" "$@"

$(TARGET).nro: $(TARGET).elf $(TARGET).nacp $(SHADERS) sync-assets $(ROMFS)/NanumGothic-OFL.txt
# The archive path or optional link objects can change across make invocations.
$(TARGET).elf: $(OFILES) Makefile link-inputs

# Guest and host clocks can differ. Recompile the adapter and shaders but
# never allow devkitA64's implicit %.a rule to overwrite an external staticlib.
ifneq ($(strip $(GAME_LIB)),)
$(GAME_LIB):
	@test -s "$@" || { echo "Missing game library. Run scripts/arm64.sh"; exit 1; }
endif
$(TARGET).nacp: link-inputs
$(BUILD)/%.o: %.c Makefile link-inputs
	@mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -MMD -MP -c $< -o $@

$(BUILD)/%.o: $(ROOT)/platform/video/%.c Makefile link-inputs
	@mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -MMD -MP -c $< -o $@

# uam can emit different instruction schedules for identical sources.
# Share one compiled binary per source, stage and compiler across NROs.
$(ROMFS)/shaders/%.dksh: shaders/% link-inputs
	@set -eu; \
	mkdir -p "$(@D)" "$(ROOT)/target/dksh"; \
	tool=$$(command -v uam); \
	if command -v sha256sum >/dev/null; then hash=sha256sum; else hash='shasum -a 256'; fi; \
	digests=$$($$hash "$$tool" "$<"); \
	key=$$(printf '%s' "$$digests" | $$hash | cut -d' ' -f1); \
	cache="$(ROOT)/target/dksh/$$key-$(@F)"; \
	if [ ! -s "$$cache" ]; then \
	    tmp="$$cache.$$$$"; trap 'rm -f "$$tmp"' EXIT; \
	    "$$tool" -s "$(subst .,,$(suffix $<))" -o "$$tmp" "$<"; \
	    mv "$$tmp" "$$cache"; \
	fi; \
	cp "$$cache" "$@"

ifneq ($(strip $(PAK)),)
sync-assets: $(PAK)
	@mkdir -p $(ROMFS)
	@cmp -s "$<" "$(ROMFS)/game.pak" || cp "$<" "$(ROMFS)/game.pak"
else
sync-assets:
	@rm -f $(ROMFS)/game.pak
endif

# OVERLAY=1 draws frame timing on screen, for measuring on the console.
.PHONY: sync-overlay
$(TARGET).nro: sync-overlay
sync-overlay:
ifeq ($(OVERLAY),1)
	@mkdir -p $(ROMFS)
	@echo 1 > $(ROMFS)/overlay
else
	@rm -f $(ROMFS)/overlay
endif

ifneq ($(strip $(VIDEO)),)
.PHONY: sync-video
$(TARGET).nro: sync-video
sync-video: $(VIDEO)
	@mkdir -p $(ROMFS)
	@cmp -s "$<" "$(ROMFS)/video.mp4" || cp "$<" "$(ROMFS)/video.mp4"
endif

clean:
	rm -rf $(BUILD) $(TARGET).nro $(TARGET).nacp $(TARGET).elf $(TARGET).map $(TARGET).lst

-include $(wildcard $(BUILD)/*.d)

# This target runs the very same archive used by the NRO on Linux ARM64,
# substituting only the C host for a deterministic test device.
.PHONY: check-arm64
check-arm64: $(GAME_LIB)
	@mkdir -p build-arm
	python3 $(ROOT)/tests/arm_inputs.py > build-arm/arm_inputs.h
ifeq ($(WEBP),1)
	$(DEVKITPRO)/devkitA64/bin/aarch64-none-elf-objcopy \
	    --redefine-sym pthread_mutex_lock=webp_check_lock \
	    --redefine-sym pthread_mutex_unlock=webp_check_unlock \
	    $(PORTLIBS)/lib/libwebp.a build-arm/libwebp.a
endif
	/usr/bin/gcc -std=gnu11 -O2 -Wall -Wextra -Werror -I$(ROOT)/include -Ibuild-arm \
	    $(ROOT)/tests/arm64_host.c network.c $(ROOT)/platform/video/video.c $(ROOT)/platform/video/ogg.c $(GAME_LIB) \
	    $(if $(filter 1,$(WEBP)),webp.c $(ROOT)/tests/arm64_webp_locks.c -I$(PORTLIBS)/include build-arm/libwebp.a) \
	    -lm -o build-arm/verify
	build-arm/verify $(if $(PAK),$(PAK),$(ROOT)/dist/game.pak) $(STAGE_PAK)
