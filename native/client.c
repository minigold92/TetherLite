#include <xpc/xpc.h>
#include <unistd.h>

// Only the system bootstrap namespace can provide this service. The worker
// sends a fresh socketpair endpoint, never a path chosen by another process.
xpc_connection_t tl_submit(int fd) {
    xpc_connection_t connection = xpc_connection_create_mach_service(
        "local.tetherlite.personal.session", NULL, XPC_CONNECTION_MACH_SERVICE_PRIVILEGED);
    if (!connection) return NULL;
    xpc_connection_set_event_handler(connection, ^(xpc_object_t event) { (void)event; });
    xpc_connection_activate(connection);
    xpc_object_t request = xpc_dictionary_create_empty();
    xpc_dictionary_set_fd(request, "session", fd);
    xpc_connection_send_message(connection, request);
    xpc_release(request);
    return connection;
}

void tl_finish(xpc_connection_t connection) {
    xpc_connection_cancel(connection);
    xpc_release(connection);
}
