#include "audio.h"
#include <assert.h>

int main(void) {
    const uint64_t now = UINT64_C(5000000000);
    const uint64_t queued = UINT64_C(16000000);
    const uint64_t fallback = now + UINT64_C(4000000);
    assert(windows_audio_correlate(now, UINT64_C(49990000), queued, fallback)
           == UINT64_C(5015000000));
    assert(windows_audio_correlate(now, UINT64_C(30000000), queued, fallback) == fallback);
    assert(windows_audio_correlate(now, now / 100 + 1, queued, fallback) == fallback);
    assert(windows_audio_correlate(now, UINT64_MAX, queued, fallback) == fallback);
    assert(windows_audio_correlate(UINT64_MAX, UINT64_MAX / 100, queued, fallback) == fallback);
    return 0;
}
