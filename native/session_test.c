#define main session_entry
#include "session.c"
#undef main
#include <assert.h>
#include <signal.h>

static void lost_peer(bool forced) {
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    pid_t child = fork();
    assert(child >= 0);
    if (!child) {
        close(pair[0]);
        if (write(pair[1], "K", 1) != 1) _exit(2);
        char go;
        if (read(pair[1], &go, 1) != 1) _exit(3);
        if (forced) raise(SIGKILL);
        _exit(0);
    }
    close(pair[1]);
    assert(alive(pair[0], 1000));
    assert(write(pair[0], "x", 1) == 1);
    assert(!alive(pair[0], 1000));
    int status;
    assert(waitpid(child, &status, 0) == child);
    if (forced) assert(WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL);
    else assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    close(pair[0]);
}

static int test_handoff(int uid, const char *pin, int worker, int timeout) {
    xpc_connection_t listener = xpc_connection_create(NULL, NULL);
    xpc_endpoint_t endpoint = xpc_endpoint_create(listener);
    xpc_connection_t client = xpc_connection_create_from_endpoint(endpoint);
    xpc_release(endpoint);
    xpc_connection_set_event_handler(client, ^(xpc_object_t e) {
        assert(xpc_get_type(e) == XPC_TYPE_ERROR);
    });
    xpc_connection_activate(client);
    xpc_object_t message = xpc_dictionary_create_empty();
    xpc_dictionary_set_fd(message, "session", worker);
    xpc_connection_send_message(client, message);
    xpc_release(message);
    int peer = accept_worker(listener, uid, pin, timeout);
    xpc_connection_cancel(client);
    xpc_release(client);
    xpc_release(listener);
    return peer;
}

static void verify_client(const char *pin) {
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    int worker = pair[0];
    assert(test_handoff(getuid()+1, pin, pair[1], 300) < 0);
    assert(test_handoff(getuid(), "0000000000000000000000000000000000000000", pair[1], 300) < 0);
    int peer = test_handoff(getuid(), pin, pair[1], 2000);
    assert(peer >= 0);
    close(pair[1]);
    uint8_t body[] = {'T','L','0','1',192,168,42,5,192,168,42,129,8,8,8,8,5,220};
    struct lease lease;
    assert(write(worker, body, sizeof(body)) == sizeof(body));
    assert(read_lease(peer, &lease));
    assert(!strcmp(lease.local, "192.168.42.5") && !strcmp(lease.dns, "8.8.8.8") && !strcmp(lease.mtu, "1500"));
    body[0] = 'X';
    assert(write(worker, body, sizeof(body)) == sizeof(body));
    assert(!read_lease(peer, &lease));
    assert(write(worker, body, 2) == 2 && !shutdown(worker, SHUT_WR));
    assert(!read_lease(peer, &lease));
    close(peer); close(worker);
    puts("PASS: signed live peer, wrong user/build rejection, malformed and partial leases");
}

int main(int argc, char **argv) {
    assert(argc == 2 && getuid() != 0);
    uint32_t ip, gw, dns;
    assert(ipv4("192.168.42.5", &ip) && ipv4("192.168.42.129", &gw));
    assert(!ipv4("1.2.3.4; echo", &dns));
    assert(valid(ip, gw, gw, 1500));
    assert(!valid(ip, ip, gw, 1500));
    assert(!valid(ip, gw, gw, 9000));
    assert(ipv4("100.100.100.100", &dns) && !valid(ip, gw, dns, 1500));
    assert(ipv4("127.0.0.1", &dns) && !valid(ip, gw, dns, 1500));
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    assert(!alive(pair[0], 5));
    assert(write(pair[1], "!", 1) == 1 && !alive(pair[0], 100));
    close(pair[0]); close(pair[1]);
    lost_peer(false);
    lost_peer(true);
    verify_client(argv[1]);
    puts("PASS: address validation, timeout, invalid heartbeat, clean exit, SIGKILL (no system configuration)");
}
