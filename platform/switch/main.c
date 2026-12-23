#include "engine_host.h"
#include "storage.h"
#include <stdio.h>
#include <switch.h>

uint64_t engine_heap_budget(void) {
    extern char *fake_heap_start, *fake_heap_end;
    uintptr_t start = (uintptr_t)fake_heap_start;
    uintptr_t end = (uintptr_t)fake_heap_end;
    return end > start ? end - start : 0;
}

int main(int argc, char **argv) {
    Result rc = romfsInit();
    if (R_FAILED(rc)) {
        fprintf(stderr, "Switch RomFS initialization failed: 0x%x\n", (unsigned)rc);
        return 1;
    }
    int result = engine_main(argc, argv);
    engine_assets_close();
    romfsExit();
    return result;
}

uint64_t engine_ticks_ns(void) {
    uint64_t ticks = armGetSystemTick();
    return (ticks / 12) * 625 + (ticks % 12) * 625 / 12;
}
