#ifndef ENGINE_SWITCH_STORAGE_H
#define ENGINE_SWITCH_STORAGE_H

#include <stdint.h>
void engine_save_select(uint64_t slot);
int32_t engine_save_write(const uint8_t *data, uint32_t count);
int32_t engine_save_read(uint8_t *data, uint32_t capacity);
int32_t engine_asset_at(uint64_t offset, uint8_t *data, uint32_t count);
int32_t engine_asset_read(uint8_t *data, uint32_t capacity);
void engine_assets_close(void);
uint32_t engine_check_mode(void);
uint32_t engine_overlay_mode(void);
int32_t engine_metrics_write(const uint8_t *data, uint32_t count, uint32_t stage);
uint32_t engine_record_mode(void);
int32_t engine_record_write(const uint8_t *data, uint32_t count, uint32_t stage);

int32_t engine_store_read(const char *name, uint32_t bank, uint8_t *data, uint32_t capacity);
int32_t engine_store_write(const char *name, uint32_t bank, const uint8_t *data, uint32_t count);
int32_t engine_capture_frame(uint32_t stage);
int32_t engine_capture_write(const uint8_t *data, uint32_t count, uint32_t stage, uint32_t frame);
int32_t engine_profile_write(const uint8_t *data, uint32_t count, uint32_t stage);
#endif
