/* check-arm64 links the Switch (newlib) libwebp into a glibc program. A newlib
 * pthread_mutex_t is four bytes and glibc would write past it into libwebp's
 * other statics. The Makefile renames libwebp's lock calls to these. The test
 * decodes on one thread, so there is nothing to lock. */
int webp_check_lock(void *mutex) { (void)mutex; return 0; }
int webp_check_unlock(void *mutex) { (void)mutex; return 0; }
