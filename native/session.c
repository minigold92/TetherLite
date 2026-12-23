// launchd owns the listener. One verified USB worker per process, no persistent routes.
#include <xpc/xpc.h>
#include <dispatch/dispatch.h>
#include <sys/time.h>
#include <SystemConfiguration/SystemConfiguration.h>
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <limits.h>
#include <net/if.h>
#include <net/if_utun.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/kern_control.h>
#include <sys/socket.h>
#include <sys/sys_domain.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

static int number(const char *s) {
    char *end = NULL;
    long v = strtol(s, &end, 10);
    return *s && !*end && v > 0 && v <= INT_MAX ? (int)v : -1;
}

static bool private_ip(uint32_t ip) {
    return (ip >> 24) == 10 || (ip >> 20) == 0xac1 || (ip >> 16) == 0xc0a8;
}

static bool ipv4(const char *s, uint32_t *out) {
    struct in_addr addr;
    if (inet_pton(AF_INET, s, &addr) != 1) return false;
    *out = ntohl(addr.s_addr);
    return true;
}

static bool valid(uint32_t local, uint32_t router, uint32_t dns, int mtu) {
    return private_ip(local) && private_ip(router) && local != router &&
        mtu >= 576 && mtu <= 1500 && dns != local &&
        (dns == router || (!private_ip(dns) && (dns >> 24) != 0 && (dns >> 24) != 127 &&
        (dns >> 24) < 224 && (dns >> 16) != 0xa9fe && (dns >> 22) != 0x191));
}

static bool conflict(uint32_t local, uint32_t router) {
    struct ifaddrs *head = NULL;
    if (getifaddrs(&head) != 0) return true;
    bool found = false;
    for (struct ifaddrs *p = head; p; p = p->ifa_next) {
        if (!(p->ifa_flags & IFF_UP) || !p->ifa_addr || p->ifa_addr->sa_family != AF_INET) continue;
        uint32_t ip = ntohl(((struct sockaddr_in *)p->ifa_addr)->sin_addr.s_addr);
        uint32_t mask = p->ifa_netmask ? ntohl(((struct sockaddr_in *)p->ifa_netmask)->sin_addr.s_addr) : 0;
        if (ip == local || ip == router || (mask && (((ip ^ local) & mask) == 0 || ((ip ^ router) & mask) == 0))) {
            found = true;
            break;
        }
    }
    freeifaddrs(head);
    return found;
}

// Authenticate each message in XPC, before looking at its private socketpair.
// A one-time check on the PID of a shared Unix socket is not sufficient.
static int accept_worker(xpc_connection_t listener, int uid, const char *hash, int timeout_ms) {
    if (uid < 1 || strlen(hash) != 40 || strspn(hash, "0123456789abcdef") != 40) return -1;
    char requirement[64];
    snprintf(requirement, sizeof(requirement), "cdhash H\"%s\"", hash);
    if (xpc_connection_set_peer_code_signing_requirement(listener, requirement) != 0) return -1;
    dispatch_queue_t queue = dispatch_queue_create("local.tetherlite.authenticate", DISPATCH_QUEUE_SERIAL);
    dispatch_semaphore_t ready = dispatch_semaphore_create(0);
    __block int received = -1;
    __block bool finished = false;
    xpc_connection_set_target_queue(listener, queue);
    xpc_connection_set_event_handler(listener, ^(xpc_object_t peer) {
        if (xpc_get_type(peer) != XPC_TYPE_CONNECTION) return;
        xpc_connection_set_target_queue(peer, queue);
        xpc_connection_set_event_handler(peer, ^(xpc_object_t message) {
            if (finished || xpc_get_type(message) != XPC_TYPE_DICTIONARY ||
                xpc_connection_get_euid(peer) != (uid_t)uid) return;
            int fd = xpc_dictionary_dup_fd(message, "session");
            if (fd < 0) return;
            if (fcntl(fd, F_SETFD, FD_CLOEXEC) < 0) { close(fd); return; }
            received = fd;
            finished = true;
            dispatch_semaphore_signal(ready);
        });
        xpc_connection_activate(peer);
    });
    xpc_connection_activate(listener);
    dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, (int64_t)timeout_ms * NSEC_PER_MSEC));
    dispatch_sync(queue, ^{ finished = true; });
    xpc_connection_cancel(listener);
    dispatch_release(ready);
    dispatch_release(queue);
    return received;
}

// The only request format is a fixed-length IPv4 lease in network byte order.
// Never accept shell strings, paths, interface names, or arbitrary routes.
struct lease {
    char local[INET_ADDRSTRLEN], router[INET_ADDRSTRLEN], dns[INET_ADDRSTRLEN], mtu[6];
    uint32_t address, gateway;
};

static bool read_lease(int fd, struct lease *out) {
    uint8_t bytes[18];
    struct timeval timeout = {.tv_sec = 3};
    if (setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) ||
        recv(fd, bytes, sizeof(bytes), MSG_WAITALL) != (ssize_t)sizeof(bytes) ||
        memcmp(bytes, "TL01", 4)) return false;
    int mtu = (bytes[16] << 8) | bytes[17];
    if (!inet_ntop(AF_INET, bytes + 4, out->local, sizeof(out->local)) ||
        !inet_ntop(AF_INET, bytes + 8, out->router, sizeof(out->router)) ||
        !inet_ntop(AF_INET, bytes + 12, out->dns, sizeof(out->dns))) return false;
    uint32_t dns;
    if (!ipv4(out->local, &out->address) || !ipv4(out->router, &out->gateway) ||
        !ipv4(out->dns, &dns) || !valid(out->address, out->gateway, dns, mtu)) return false;
    snprintf(out->mtu, sizeof(out->mtu), "%d", mtu);
    return true;
}

static int tunnel(char name[IFNAMSIZ]) {
    struct ctl_info info = {.ctl_name = UTUN_CONTROL_NAME};
    int fd = socket(PF_SYSTEM, SOCK_DGRAM, SYSPROTO_CONTROL);
    if (fd < 0 || ioctl(fd, CTLIOCGINFO, &info) || fcntl(fd, F_SETFD, FD_CLOEXEC) < 0) return -1;
    struct sockaddr_ctl sa = {.sc_len = sizeof(sa), .sc_family = AF_SYSTEM,
        .ss_sysaddr = AF_SYS_CONTROL, .sc_id = info.ctl_id, .sc_unit = 0};
    socklen_t n = IFNAMSIZ;
    if (connect(fd, (struct sockaddr *)&sa, sizeof(sa)) ||
        getsockopt(fd, SYSPROTO_CONTROL, UTUN_OPT_IFNAME, name, &n) ||
        fcntl(fd, F_SETFL, O_NONBLOCK) < 0) return -1;
    return fd;
}

static bool send_fd(int peer, int fd) {
    char flag = 'T';
    struct iovec vec = {&flag, 1};
    union { struct cmsghdr align; unsigned char bytes[CMSG_SPACE(sizeof(int))]; } control = {0};
    struct msghdr msg = {.msg_iov = &vec, .msg_iovlen = 1, .msg_control = control.bytes, .msg_controllen = sizeof(control.bytes)};
    struct cmsghdr *hdr = CMSG_FIRSTHDR(&msg);
    hdr->cmsg_level = SOL_SOCKET;
    hdr->cmsg_type = SCM_RIGHTS;
    hdr->cmsg_len = CMSG_LEN(sizeof(fd));
    memcpy(CMSG_DATA(hdr), &fd, sizeof(fd));
    return sendmsg(peer, &msg, 0) == 1;
}

static bool configure(const char *name, const char *addr, const char *router, const char *mtu) {
    pid_t pid = fork();
    if (pid == 0) {
        execl("/sbin/ifconfig", "ifconfig", name, "inet", addr, router, "netmask", "255.255.255.255", "mtu", mtu, "up", (char *)NULL);
        _exit(127);
    }
    int status;
    return pid > 0 && waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
}

static void put(CFMutableDictionaryRef dict, CFStringRef key, const char *text, bool array) {
    CFStringRef value = CFStringCreateWithCString(NULL, text, kCFStringEncodingASCII);
    if (array) {
        const void *items[] = {value};
        CFArrayRef list = CFArrayCreate(NULL, items, 1, &kCFTypeArrayCallBacks);
        CFDictionarySetValue(dict, key, list);
        CFRelease(list);
    } else CFDictionarySetValue(dict, key, value);
    CFRelease(value);
}

// Add only. Never remove/replace another session's keys, even after a failed start.
static bool publish(SCDynamicStoreRef store, const char *name, const char *ip, const char *gw, const char *resolver) {
    CFMutableDictionaryRef dns = CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    put(dns, kSCPropNetDNSServerAddresses, resolver, true);
    put(dns, kSCPropInterfaceName, name, false);
    CFMutableDictionaryRef v4 = CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    put(v4, kSCPropInterfaceName, name, false);
    put(v4, kSCPropNetIPv4Addresses, ip, true);
    put(v4, kSCPropNetIPv4DestAddresses, gw, true);
    put(v4, kSCPropNetIPv4SubnetMasks, "255.255.255.255", true);
    put(v4, kSCPropNetIPv4Router, gw, false);
    int one = 1;
    CFNumberRef rank = CFNumberCreate(NULL, kCFNumberIntType, &one);
    CFDictionarySetValue(v4, kSCPropNetOverridePrimary, rank);
    CFRelease(rank);
    bool ok = SCDynamicStoreAddTemporaryValue(store, CFSTR("State:/Network/Service/TetherLite/DNS"), dns)
        && SCDynamicStoreAddTemporaryValue(store, CFSTR("State:/Network/Service/TetherLite/IPv4"), v4);
    CFRelease(v4);
    CFRelease(dns);
    return ok;
}

static bool alive(int fd, int ms) {
    struct pollfd wait = {.fd = fd, .events = POLLIN};
    char byte;
    return poll(&wait, 1, ms) == 1 && wait.revents == POLLIN && read(fd, &byte, 1) == 1 && byte == 'K';
}

int main(int argc, char **argv) {
    if (argc != 3 || geteuid() != 0) return 1;
    if (!access("/private/var/run/local.tetherlite.personal.session.setup", F_OK)) return 1;
    xpc_connection_t listener = xpc_connection_create_mach_service(
        "local.tetherlite.personal.session", NULL, XPC_CONNECTION_MACH_SERVICE_LISTENER);
    if (!listener) return 2;
    int peer = accept_worker(listener, number(argv[1]), argv[2], 4000);
    xpc_release(listener);
    struct lease lease;
    if (peer < 0 || !read_lease(peer, &lease)) return 2;
    if (!access("/private/var/run/local.tetherlite.personal.session.setup", F_OK)) return 2;
    if (conflict(lease.address, lease.gateway)) {
        if (write(peer, "C", 1) == 1) (void)alive(peer, 1000);
        return 4;
    }
    char name[IFNAMSIZ] = {0};
    int fd = tunnel(name);
    if (fd < 0 || !send_fd(peer, fd) || !alive(peer, 3000)) return 5;
    if (!configure(name, lease.local, lease.router, lease.mtu) || !alive(peer, 3000)) return 6;
    SCDynamicStoreRef store = SCDynamicStoreCreate(NULL, CFSTR("TetherLite"), NULL, NULL);
    if (!store) return 7;
    bool ok = publish(store, name, lease.local, lease.router, lease.dns);
    if (ok && write(peer, "R", 1) == 1) {
        // Client death closes the stream immediately; a hung client loses its lease too.
        while (alive(peer, 6000)) {}
    }
    CFRelease(store);
    close(fd);
    close(peer);
    return ok ? 0 : 8;
}
