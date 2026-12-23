#ifndef ENGINE_SWITCH_NETWORK_H
#define ENGINE_SWITCH_NETWORK_H
#include <stdint.h>

/* Each IP is four octets in network order. Port values are host endian.
 * Sending/receiving returns -2 when the socket would block, -1 on I/O error. */
int engine_udp_open(const uint8_t *ip, uint16_t port, const uint8_t *group, const uint8_t *iface);
void engine_udp_close(int fd);
int engine_udp_interface(int fd, const uint8_t *iface);
int engine_udp_local(int fd, uint8_t *ip, uint16_t *port);
int engine_udp_send(int fd, const uint8_t *ip, uint16_t port, const uint8_t *data, uint32_t count);
int engine_udp_receive(int fd, uint8_t *ip, uint16_t *port, uint8_t *data, uint32_t cap);
#endif
