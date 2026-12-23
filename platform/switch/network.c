/* libnx socket adapter. Socket services are acquired only for network games.
 * The non-Switch branch lets the same datagrams exercise the FFI in host tests. */
#include <arpa/inet.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <errno.h>
#include "network.h"
#include <string.h>
#include <unistd.h>
#include <fcntl.h>
#ifdef __SWITCH__
#include <switch.h>
#include <stdatomic.h>
static atomic_flag gate = ATOMIC_FLAG_INIT;
static unsigned refs;
static void lock_driver(void){while(atomic_flag_test_and_set(&gate)) svcSleepThread(10000);}
static int acquire(void) {
    lock_driver();
    int ok = refs || R_SUCCEEDED(socketInitializeDefault());
    if (ok) ++refs;
    atomic_flag_clear(&gate);
    return ok;
}
static void release(void) {
    lock_driver();
    if (--refs == 0) socketExit();
    atomic_flag_clear(&gate);
}
#else
static int acquire(void) {return 1;}
static void release(void) {}
#endif

static struct sockaddr_in address(const uint8_t *ip,uint16_t port) {
    struct sockaddr_in a={0};
    a.sin_family=AF_INET;
    a.sin_port=htons(port);
    memcpy(&a.sin_addr,ip,4);
    return a;
}
int engine_udp_open(const uint8_t *ip,uint16_t port,const uint8_t *group,const uint8_t *iface){
    if (!acquire()) return -1;
    int fd=socket(AF_INET,SOCK_DGRAM,IPPROTO_UDP);
    if(fd<0){release();return -1;}
    int one=1;
    int flags=fcntl(fd,F_GETFL,0);
    if(flags<0 || fcntl(fd,F_SETFL,flags|O_NONBLOCK)<0)goto bad;
    if(group){
        if(setsockopt(fd,SOL_SOCKET,SO_REUSEADDR,&one,sizeof one)<0)goto bad;
#ifdef SO_REUSEPORT
        (void)setsockopt(fd,SOL_SOCKET,SO_REUSEPORT,&one,sizeof one);
#endif
    }
    struct sockaddr_in a=address(ip,port);
    if(bind(fd,(struct sockaddr *)&a,sizeof a)<0)goto bad;
    if(group){
        struct ip_mreq m={0};
        memcpy(&m.imr_multiaddr,group,4);
        memcpy(&m.imr_interface,iface,4);
        if(setsockopt(fd,IPPROTO_IP,IP_ADD_MEMBERSHIP,&m,sizeof m)<0){
            close(fd);release();return -2;
        }
    }
    return fd;
bad:
    close(fd); release(); return -1;
}
void engine_udp_close(int fd){close(fd);release();}
int engine_udp_interface(int fd,const uint8_t *iface){
    unsigned char one=1;
    struct in_addr ip;
    memcpy(&ip,iface,4);
    if(setsockopt(fd,IPPROTO_IP,IP_MULTICAST_TTL,&one,sizeof one)<0 ||
       setsockopt(fd,IPPROTO_IP,IP_MULTICAST_LOOP,&one,sizeof one)<0) return -1;
    return setsockopt(fd,IPPROTO_IP,IP_MULTICAST_IF,&ip,sizeof ip);
}
int engine_udp_local(int fd,uint8_t *ip,uint16_t *port){
    struct sockaddr_in a={0};socklen_t len=sizeof a;
    if(getsockname(fd,(struct sockaddr *)&a,&len)<0)return -1;
    memcpy(ip,&a.sin_addr,4);*port=ntohs(a.sin_port);return 0;
}
static int failure(void){return errno==EAGAIN || errno==EWOULDBLOCK || errno==EINTR ? -2:-1;}
int engine_udp_send(int fd,const uint8_t *ip,uint16_t port,const uint8_t *data,uint32_t count){
    struct sockaddr_in a=address(ip,port);
    ssize_t n=sendto(fd,data,count,0,(struct sockaddr *)&a,sizeof a);
    return n<0?failure():((uint32_t)n==count?0:-1);
}
int engine_udp_receive(int fd,uint8_t *ip,uint16_t *port,uint8_t *data,uint32_t cap){
    struct sockaddr_in a={0};socklen_t len=sizeof a;
    ssize_t n=recvfrom(fd,data,cap,0,(struct sockaddr *)&a,&len);
    if(n<0)return failure();
    memcpy(ip,&a.sin_addr,4);*port=ntohs(a.sin_port);return (int)n;
}
