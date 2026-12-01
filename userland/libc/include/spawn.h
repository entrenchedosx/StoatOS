#ifndef _SPAWN_H
#define _SPAWN_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <sys/types.h>

/* Only file actions that duplicate or close a descriptor exist. */
typedef struct {
    int count;
    struct {
        int child, parent;
    } actions[16];
} posix_spawn_file_actions_t;
typedef int posix_spawnattr_t;

int posix_spawn_file_actions_init(posix_spawn_file_actions_t *actions);
int posix_spawn_file_actions_destroy(posix_spawn_file_actions_t *actions);
int posix_spawn_file_actions_adddup2(posix_spawn_file_actions_t *actions, int fd, int new_fd);
int posix_spawn_file_actions_addclose(posix_spawn_file_actions_t *actions, int fd);
int posix_spawn(pid_t *pid, const char *path, const posix_spawn_file_actions_t *actions, const posix_spawnattr_t *attributes,
                char *const argv[], char *const envp[]);


__END_DECLS

#endif
