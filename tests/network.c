// Exercise the exact socket FFI used by a console game, on host loopback.
#include "../platform/switch/network.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static const uint8_t loop[4] = {127,0,0,1};
static const uint8_t group[4] = {239,255,65,88};
static const uint8_t any[4] = {0};
static const uint8_t hello[] = {0,42,0xff,0x91,1,0};

static uint16_t receive_from(int fd, uint16_t expected) {
    uint8_t ip[4], data[sizeof hello + 1];
    uint16_t port = 0;
    int n = -2;
    for (int i = 0; n == -2 && i < 1000; ++i) {
        n = engine_udp_receive(fd,ip,&port,data,sizeof data);
        if (n == -2) usleep(1000);
    }
    assert(n == sizeof hello && memcmp(data,hello,n) == 0);
    assert(memcmp(ip,loop,4) == 0 && port == expected);
    return port;
}
int main(void) {
    uint8_t ip[4], data[8];
    uint16_t discovery = 0, host_port = 0, client_port = 0;
    int first = engine_udp_open(any,0,group,loop);
    assert(first >= 0 && engine_udp_local(first,ip,&discovery) == 0 && discovery != 0);
    int second = engine_udp_open(any,discovery,group,loop);
    int host = engine_udp_open(loop,0,NULL,NULL);
    int client = engine_udp_open(loop,0,NULL,NULL);
    assert(second >= 0 && host >= 0 && client >= 0);
    assert(engine_udp_local(host,ip,&host_port) == 0 && host_port != 0 && memcmp(ip,loop,4) == 0);
    assert(engine_udp_receive(client,ip,&client_port,data,sizeof data) == -2);
    assert(engine_udp_local(client,ip,&client_port) == 0 && client_port != 0);
    assert(engine_udp_interface(host,loop) == 0);
    assert(engine_udp_send(host,group,discovery,hello,sizeof hello) == 0);
    uint16_t endpoint = receive_from(first,host_port);
    receive_from(second,host_port);
    engine_udp_close(first);
    engine_udp_close(second);
    assert(engine_udp_send(client,loop,endpoint,hello,sizeof hello) == 0);
    receive_from(host,client_port);
    assert(engine_udp_send(host,loop,client_port,hello,sizeof hello) == 0);
    receive_from(client,host_port);
    engine_udp_close(client);
    engine_udp_close(host);
    puts("Switch socket adapter passed same-port discovery and loopback UDP echo");
}
