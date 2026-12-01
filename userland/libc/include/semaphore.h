/* Unnamed counting semaphores shared by the threads of one process. Named
 * semaphores (sem_open) and process-shared semaphores do not exist. */
#ifndef _SEMAPHORE_H
#define _SEMAPHORE_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <time.h>

typedef struct {
    volatile unsigned __value;
    volatile unsigned __waiters;
} sem_t;

#define SEM_VALUE_MAX 2147483647

int sem_init(sem_t *sem, int shared, unsigned value); /* shared != 0 fails with ENOSYS */
int sem_destroy(sem_t *sem);
int sem_wait(sem_t *sem);
int sem_trywait(sem_t *sem);
int sem_timedwait(sem_t *restrict sem, const struct timespec *restrict deadline); /* CLOCK_REALTIME */
int sem_post(sem_t *sem);
int sem_getvalue(sem_t *restrict sem, int *restrict value);


__END_DECLS

#endif
