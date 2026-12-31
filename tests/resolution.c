#include "../platform/switch/resolution.h"
#include <assert.h>
#include <stdio.h>
int main(void) {
    ResolutionScale state = {0};
    for (int i=0; i<500; ++i) resolution_sample(&state, false, 90000000);
    assert(resolution_height(state.level)==720);
    for (int i=0; i<5; ++i) resolution_sample(&state, true, 17000000);
    assert(!state.level);
    resolution_sample(&state, true, 12000000);
    for (unsigned level=1;level<4;++level) {
        for (int i=0; i<(level==1 ? 6 : 36); ++i) resolution_sample(&state, true, 18000000);
        assert(state.level==level);
        assert((resolution_height(level)*16)%9==0);
    }
    for (int i=0; i<300; ++i) resolution_sample(&state, true, 18000000);
    assert(resolution_height(state.level)==360);
    for (int i=0; i<119; ++i) resolution_sample(&state, true, 8000000);
    assert(state.level==3);
    for (int i=0; i<310; ++i) resolution_sample(&state, true, 8000000);
    assert(state.level==0 && state.lowest==3);
    puts("Switch resolution hysteresis OK");
}
