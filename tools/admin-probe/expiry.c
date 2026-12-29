// Linux probe only. Advance the server's wall clock while a player stays
// connected. Leave ticks, timeouts and the machine's clock alone.
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

int clock_gettime(clockid_t clock, struct timespec *time) {
    int result = syscall(SYS_clock_gettime, clock, time);
    if (!result && clock == CLOCK_REALTIME && !access("advance-clock", F_OK))
        time->tv_sec += 40 * 86400;
    return result;
}
