/* The TigerOS system audio mixer (ABI 1.16).
 *
 * One device-independent output: 48 kHz, two channels, interleaved signed
 * 16-bit samples. Several processes may write; their frames are queued in
 * arrival order in a bounded ring. A write that does not fit returns a short
 * count instead of blocking, so a player can wait and continue.
 *
 * These are syscall shims, so they are `static inline` here rather than a libc
 * object: the image links libc with --whole-archive, and a translation unit
 * nobody calls would otherwise be copied into every program in the image.
 */
#ifndef TIGER_AUDIO_H
#define TIGER_AUDIO_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <tiger/syscall.h>

#define TIGER_AUDIO_RATE 48000
#define TIGER_AUDIO_CHANNELS 2
#define TIGER_AUDIO_FRAME_BYTES 4
/* Largest single audio_write; longer buffers are split. */
#define TIGER_AUDIO_MAX_WRITE 16384

/* AUDIO_INFO result. */
struct tiger_audio_info {
    uint32_t present;       /* 1 when a device is initialised */
    uint32_t rate;          /* frames per second */
    uint32_t channels;
    uint32_t volume;        /* 0..100 */
    uint32_t muted;
    uint32_t queued_frames; /* frames waiting in the mixer ring */
    uint32_t played_frames; /* frames handed to the device since boot */
    uint32_t starved_frames;
};

/* Fills `out`; returns 0 or -1 with errno (ENODEV when there is no device). */
static inline int audio_info(struct tiger_audio_info *out)
{
    if (!out) {
        errno = EINVAL;
        return -1;
    }
    long result = tiger_syscall(TIGER_SYS_AUDIO_INFO, (long)(uintptr_t)out, (long)sizeof(*out), 0, 0);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    return 0;
}

/* Queues interleaved S16 stereo frames. Returns the number of bytes accepted,
 * which may be short when the ring is full, or -1 with errno. */
static inline long audio_write(const void *samples, size_t bytes)
{
    if (!samples || bytes == 0 || bytes % TIGER_AUDIO_FRAME_BYTES != 0) {
        errno = EINVAL;
        return -1;
    }
    const unsigned char *source = samples;
    size_t written = 0;
    while (written < bytes) {
        size_t chunk = bytes - written > TIGER_AUDIO_MAX_WRITE ? TIGER_AUDIO_MAX_WRITE : bytes - written;
        chunk -= chunk % TIGER_AUDIO_FRAME_BYTES;
        if (chunk == 0) {
            break;
        }
        long accepted = tiger_syscall(TIGER_SYS_AUDIO_WRITE, (long)(uintptr_t)(source + written), (long)chunk, 0, 0);
        if (accepted < 0) {
            if (written) {
                return (long)written;
            }
            errno = (int)-accepted;
            return -1;
        }
        if (accepted == 0) {
            /* The mixer ring is full: report progress and let the caller wait. */
            break;
        }
        written += (size_t)accepted;
        if ((size_t)accepted < chunk) {
            break;
        }
    }
    return (long)written;
}

/* Sets the gain (0..100) and returns the new value, or -1. */
static inline int audio_volume(int volume)
{
    long state = tiger_syscall(TIGER_SYS_AUDIO_CONTROL, volume < 0 ? -1 : (long)volume, -1, 0, 0);
    if (state < 0) {
        errno = (int)-state;
        return -1;
    }
    return (int)(state & 0xff);
}

/* Sets mute and returns the new state, or -1. */
static inline int audio_mute(int mute)
{
    long state = tiger_syscall(TIGER_SYS_AUDIO_CONTROL, -1, mute < 0 ? -1 : (mute ? 1 : 0), 0, 0);
    if (state < 0) {
        errno = (int)-state;
        return -1;
    }
    return (int)((state >> 8) & 1);
}

/* Sets either value, with -1 meaning "leave unchanged". Returns the packed
 * state (volume | mute << 8) or -1. */
static inline int audio_set(int volume, int mute)
{
    long state = tiger_syscall(TIGER_SYS_AUDIO_CONTROL, volume < 0 ? -1 : (long)volume, mute < 0 ? -1 : (mute ? 1 : 0), 0, 0);
    if (state < 0) {
        errno = (int)-state;
        return -1;
    }
    return (int)state;
}

__END_DECLS

#endif
