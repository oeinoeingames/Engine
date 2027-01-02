/* The few pthread calls video.c makes, on Win32. MSVC has no pthread. */
#ifndef ENGINE_VIDEO_THREAD_WIN_H
#define ENGINE_VIDEO_THREAD_WIN_H
#include <windows.h>
#include <process.h>
#include <stdint.h>
#include <stdlib.h>

typedef HANDLE pthread_t;
typedef SRWLOCK pthread_mutex_t;
typedef CONDITION_VARIABLE pthread_cond_t;
typedef size_t pthread_attr_t;

static inline void pthread_mutex_init(pthread_mutex_t *m, void *a) { (void)a; InitializeSRWLock(m); }
static inline void pthread_mutex_lock(pthread_mutex_t *m) { AcquireSRWLockExclusive(m); }
static inline void pthread_mutex_unlock(pthread_mutex_t *m) { ReleaseSRWLockExclusive(m); }
static inline void pthread_mutex_destroy(pthread_mutex_t *m) { (void)m; }
static inline void pthread_cond_init(pthread_cond_t *c, void *a) { (void)a; InitializeConditionVariable(c); }
static inline void pthread_cond_wait(pthread_cond_t *c, pthread_mutex_t *m) { SleepConditionVariableSRW(c, m, INFINITE, 0); }
static inline void pthread_cond_signal(pthread_cond_t *c) { WakeConditionVariable(c); }
static inline void pthread_cond_destroy(pthread_cond_t *c) { (void)c; }
static inline void pthread_attr_init(pthread_attr_t *a) { *a = 0; }
static inline void pthread_attr_setstacksize(pthread_attr_t *a, size_t bytes) { *a = bytes; }
static inline void pthread_attr_destroy(pthread_attr_t *a) { (void)a; }

typedef struct { void *(*entry)(void *); void *arg; } VideoThreadStart;
static unsigned __stdcall video_thread_entry(void *context) {
    VideoThreadStart start = *(VideoThreadStart *)context;
    free(context);
    start.entry(start.arg);
    return 0;
}
static inline int pthread_create(pthread_t *thread, const pthread_attr_t *attr,
                                 void *(*entry)(void *), void *arg) {
    VideoThreadStart *start = (VideoThreadStart *)malloc(sizeof(*start));
    if (!start) return -1;
    start->entry = entry;
    start->arg = arg;
    *thread = (HANDLE)_beginthreadex(NULL, (unsigned)*attr, video_thread_entry, start,
                                     STACK_SIZE_PARAM_IS_A_RESERVATION, NULL);
    if (*thread) return 0;
    free(start);
    return -1;
}
static inline void pthread_join(pthread_t thread, void **result) {
    (void)result;
    WaitForSingleObject(thread, INFINITE);
    CloseHandle(thread);
}
#endif
