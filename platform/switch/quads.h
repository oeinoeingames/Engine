/* GPU drawing of EngineFrame.quads. Images are copied to textures once per
   key and revision. Call only while the previous frame has finished. */
#ifndef ENGINE_SWITCH_QUADS_H
#define ENGINE_SWITCH_QUADS_H
#include "engine_host.h"
#include <deko3d.h>
#include <stdbool.h>

/* Consecutive image descriptors used: one atlas and the large images. */
#define QUAD_IMAGES 65

typedef struct SwitchQuads SwitchQuads;
SwitchQuads *switch_quads_open(DkDevice device, const DkShader *vertex, const DkShader *fragment);
/* Read the frame's images and write their descriptors. upload_bytes may be NULL. */
bool switch_quads_prepare(SwitchQuads *quads, const EngineFrame *frame, uint64_t frame_index,
                          DkImageDescriptor *descriptors, uint64_t *upload_bytes);
void switch_quads_upload(SwitchQuads *quads, DkCmdBuf commands);
/* The caller binds the render target, viewport, blending and descriptor sets. */
void switch_quads_draw(SwitchQuads *quads, DkCmdBuf commands, unsigned first_slot);
uint32_t switch_quads_draws(const SwitchQuads *quads);
uint64_t switch_quads_bytes(const SwitchQuads *quads);
void switch_quads_close(SwitchQuads *quads);
#endif
