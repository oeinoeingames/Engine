#include "storage.h"

#include <errno.h>
#include <limits.h>
#include <inttypes.h>
#include <stdbool.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

#define SAVE_DIR "sdmc:/switch"
static char prefix[56] = SAVE_DIR "/night-relay";
static char save_path[80] = SAVE_DIR "/night-relay.save";

void engine_save_select(uint64_t slot) {
    if (slot) {
        snprintf(prefix, sizeof prefix, SAVE_DIR "/relay-%016" PRIx64, slot);
    } else {
        snprintf(prefix, sizeof prefix, SAVE_DIR "/night-relay");
    }
    snprintf(save_path, sizeof save_path, "%s.save", prefix);
}

#define ASSET_PATH "romfs:/game.pak"

static int32_t read_file(const char *path, uint8_t *data, uint32_t capacity) {
    FILE *file = fopen(path, "rb");
    if (!file) return errno == ENOENT ? 0 : -1;

    long size = fseek(file, 0, SEEK_END) == 0 ? ftell(file) : -1;
    int32_t result = -1;
    if (size >= 0 && size <= INT32_MAX) {
        if (!data) {
            result = (int32_t)size;
        } else if ((uint32_t)size <= capacity && fseek(file, 0, SEEK_SET) == 0 &&
                   fread(data, 1, (size_t)size, file) == (size_t)size) {
            result = (int32_t)size;
        }
    }
    if (fclose(file) != 0) return -1;
    return result;
}

static int32_t write_atomic(const char *path, const uint8_t *data, uint32_t count) {
    char temp_path[88], backup_path[88];
    if (snprintf(temp_path, sizeof temp_path, "%s.tmp", path) >= (int)sizeof temp_path ||
        snprintf(backup_path, sizeof backup_path, "%s.bak", path) >= (int)sizeof backup_path) return -1;
    if (count && !data) return -1;
    if (mkdir(SAVE_DIR, 0777) != 0 && errno != EEXIST) return -1;
    FILE *file = fopen(temp_path, "wb");
    if (!file) return -1;
    bool ok = (count == 0 || fwrite(data, 1, count, file) == count) && fflush(file) == 0;
    if (ok) ok = fsync(fileno(file)) == 0;
    if (fclose(file) != 0) ok = false;
    if (!ok) {
        unlink(temp_path);
        return -1;
    }
    if (rename(temp_path, path) == 0) return 0;

    // Horizon's filesystem may require an unused rename destination.
    // Keep the previous save readable throughout the replacement.
    struct stat previous;
    if (stat(path, &previous) == 0 &&
        (unlink(backup_path) == 0 || errno == ENOENT) &&
        rename(path, backup_path) == 0) {
        if (rename(temp_path, path) == 0) return 0;
        rename(backup_path, path);
    }
    unlink(temp_path);
    return -1;
}

int32_t engine_save_write(const uint8_t *data, uint32_t count) {
    return write_atomic(save_path, data, count);
}

int32_t engine_save_read(uint8_t *data, uint32_t capacity) {
    char backup_path[88];
    snprintf(backup_path, sizeof backup_path, "%s.bak", save_path);
    int32_t result = read_file(save_path, data, capacity);
    return result == 0 ? read_file(backup_path, data, capacity) : result;
}

// Game-thread only. Keep one buffered ROMFS handle for all music blocks.
static FILE *pack_handle;
int32_t engine_asset_at(uint64_t offset, uint8_t *data, uint32_t count) {
    if (offset > INT32_MAX || (count && !data)) return -1;
    if (!pack_handle) pack_handle = fopen(ASSET_PATH, "rb");
    if (!pack_handle || fseek(pack_handle, (long)offset, SEEK_SET) != 0) return -1;
    return fread(data,1,count,pack_handle) == count ? 0 : -1;
}

int32_t engine_asset_read(uint8_t *data, uint32_t capacity) {
    return read_file(ASSET_PATH, data, capacity);
}

void engine_assets_close(void) {
    if (pack_handle) fclose(pack_handle);
    pack_handle = NULL;
}

uint32_t engine_overlay_mode(void) {
    return read_file("romfs:/overlay", NULL, 0) > 0;
}

uint32_t engine_check_mode(void) {
    return read_file("romfs:/check", NULL, 0) > 0;
}

int32_t engine_metrics_write(const uint8_t *data, uint32_t count, uint32_t stage) {
    const char *path = stage ? SAVE_DIR "/night-relay-3d.json" : SAVE_DIR "/night-relay-2d.json";
    return write_atomic(path, data, count);
}

// Explicit opt-in for a project. Never record other titles or auto-play tests.
uint32_t engine_record_mode(void) {
    char marker[80];
    snprintf(marker, sizeof marker, "%s.record", prefix);
    uint8_t flag[3];
    int32_t n = read_file(marker, flag, sizeof flag);
    return !engine_check_mode() && n >= 1 && flag[0] == '1' &&
        (n == 1 || (n == 2 && flag[1] == '\n') ||
         (n == 3 && flag[1] == '\r' && flag[2] == '\n'));
}

int32_t engine_record_write(const uint8_t *data, uint32_t count, uint32_t stage) {
    char path[80];
    if (!engine_record_mode()) return -1;
    snprintf(path, sizeof path, "%s-%sd-input.json", prefix, stage ? "3" : "2");
    return write_atomic(path, data, count);
}

// Namespace only. Keys are encoded in the store, never used as paths.
static bool storage_path(char out[128], const char *name, uint32_t bank) {
    if (!name || !*name || bank > 1) return false;
    size_t i = 0;
    for (; name[i]; ++i) {
        char c = name[i];
        if (i >= 48 || !((c>='a' && c<='z') || (c>='A' && c<='Z') ||
                          (c>='0' && c<='9') || c=='_' || c=='-')) return false;
    }
    int n = snprintf(out, 128, SAVE_DIR "/relay/%s.%u", name, bank);
    return n > 0 && n < 128;
}

int32_t engine_store_read(const char *name, uint32_t bank, uint8_t *data, uint32_t capacity) {
    char path[128];
    return storage_path(path,name,bank) ? read_file(path, data, capacity) : -1;
}

int32_t engine_store_write(const char *name, uint32_t bank, const uint8_t *data, uint32_t count) {
    char path[128];
    if (!storage_path(path,name,bank) || !data || !count) return -1;
    if (mkdir(SAVE_DIR, 0777) != 0 && errno != EEXIST) return -1;
    if (mkdir(SAVE_DIR "/relay", 0777) != 0 && errno != EEXIST) return -1;
    return write_atomic(path, data, count);
}

int32_t engine_profile_write(const uint8_t *data, uint32_t count, uint32_t stage) {
    const char *path = stage ? SAVE_DIR "/night-relay-3d.profile.json" : SAVE_DIR "/night-relay-2d.profile.json";
    return write_atomic(path, data, count);
}

// Frame numbers are decimal, zero-based, and strictly scoped to one measurement
// build. Neither ordinary games nor input recording can enable RAM capture.
int32_t engine_capture_frame(uint32_t stage) {
    if (!engine_check_mode() || stage > 1) return -1;
    const char *path = stage ? SAVE_DIR "/night-relay-3d.capture" : SAVE_DIR "/night-relay-2d.capture";
    uint8_t buf[6];
    int32_t n = read_file(path, buf, sizeof buf);
    if (!n) return -1;
    if (n < 0) return -2;
    if (buf[n-1] == '\n') {
        --n;
        if (n && buf[n-1] == '\r') --n;
    }
    if (n < 1 || n > 4) return -2;
    int32_t frame = 0;
    for (int32_t i=0; i<n; ++i) {
        if (buf[i] < '0' || buf[i] > '9') return -2;
        frame = frame*10 + buf[i]-'0';
    }
    return frame < 4096 ? frame : -2;
}

int32_t engine_capture_write(const uint8_t *data, uint32_t count, uint32_t stage, uint32_t frame) {
    if (!data || count == 0 || frame >= 4096 || engine_capture_frame(stage) != (int32_t)frame)
        return -1;
    const char *path = stage ? SAVE_DIR "/night-relay-3d.ram" : SAVE_DIR "/night-relay-2d.ram";
    return write_atomic(path, data, count);
}
