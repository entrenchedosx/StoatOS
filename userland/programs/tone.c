/* tone — play a tone through the TigerOS audio mixer.
 *
 *   tone [seconds] [frequency]
 *
 * Defaults to one second of 440 Hz. The waveform is generated with a
 * fixed-point quadrature oscillator (no libm), faded in and out over 5 ms so
 * starting and stopping do not click, and written to the system mixer in
 * whatever sizes it accepts. Prints a marker the audio test looks for.
 */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <tiger/audio.h>
#include <unistd.h>

#define FRAMES_PER_BLOCK 512

static short block[FRAMES_PER_BLOCK * 2];

/* ---------------------------------------------------- hostile API checks
 *
 * The audio calls take a user pointer and two user-supplied numbers, and they
 * run in the kernel. These checks drive them the way a hostile program would:
 * lengths that do not match the record, lengths that are not a whole number of
 * frames, pointers to unmapped memory, a kernel pointer, and out-of-range
 * control values. Each one must be refused *and* leave the device state and
 * the caller's buffer alone.
 */
static int hostile_failures;

static void hostile(const char *name, int ok, long detail)
{
    if (!ok) {
        hostile_failures++;
    }
    printf("tone: hostile %s %s detail=%ld\n", name, ok ? "ok" : "FAIL", detail);
}

static long raw_audio_info(unsigned long buffer, unsigned long length)
{
    return tiger_syscall(TIGER_SYS_AUDIO_INFO, (long)buffer, (long)length, 0, 0);
}

static void check_audio_api(void)
{
    /* A guarded record: a refused call must not write even one byte. */
    unsigned char guard[64];
    memset(guard, 0xa5, sizeof guard);
    struct tiger_audio_info *info = (struct tiger_audio_info *)(guard + 8);
    memset(guard + 8, 0, sizeof *info);

    hostile("info-short", raw_audio_info((unsigned long)info, 31) == -22, raw_audio_info((unsigned long)info, 31));
    hostile("info-long", raw_audio_info((unsigned long)info, 33) == -22, raw_audio_info((unsigned long)info, 33));
    hostile("info-null", raw_audio_info(0, sizeof *info) == -14, raw_audio_info(0, sizeof *info));
    int untouched = 1;
    for (int i = 0; i < 8; i++) {
        untouched = untouched && guard[i] == 0xa5 && guard[40 + i] == 0xa5;
    }
    hostile("info-guard", untouched, 0);

    /* A buffer that is readable but the length is not a whole frame or not a
     * legal request size. */
    static unsigned char samples[16384];
    hostile("write-zero", tiger_syscall(TIGER_SYS_AUDIO_WRITE, (long)(unsigned long)samples, 0, 0, 0) == -22, 0);
    hostile("write-odd", tiger_syscall(TIGER_SYS_AUDIO_WRITE, (long)(unsigned long)samples, 6, 0, 0) == -22, 0);
    hostile("write-big", tiger_syscall(TIGER_SYS_AUDIO_WRITE, (long)(unsigned long)samples, 16388, 0, 0) == -22, 0);
    /* Unmapped user memory and a kernel address are both refusals, not faults. */
    hostile("write-unmapped", tiger_syscall(TIGER_SYS_AUDIO_WRITE, 0x1000, 4096, 0, 0) == -14, 0);
    hostile("write-kernel", tiger_syscall(TIGER_SYS_AUDIO_WRITE, (long)0xffff800000000000ULL, 4096, 0, 0) == -14, 0);

    /* Control: out-of-range values are refused, and the state does not move.
     * The baseline is taken once and never overwritten, so the comparison is
     * against the state before the call and not against itself. */
    struct tiger_audio_info before;
    struct tiger_audio_info after;
    audio_info(&before);
    long refused = tiger_syscall(TIGER_SYS_AUDIO_CONTROL, 101, -1, 0, 0);
    hostile("control-volume", refused == -22, refused);
    audio_info(&after);
    hostile("control-volume-kept", after.volume == before.volume && after.muted == before.muted, (long)after.volume);

    long bad_mute = tiger_syscall(TIGER_SYS_AUDIO_CONTROL, -1, 2, 0, 0);
    audio_info(&after);
    hostile("control-mute", bad_mute == -22 && after.muted == before.muted, bad_mute);

    /* One refused argument must refuse the whole call: a request that sets a
     * legal volume and an illegal mute leaves neither applied. This is the
     * fails-first case for TIG-SEC-033. */
    long mixed = tiger_syscall(TIGER_SYS_AUDIO_CONTROL, 55, 2, 0, 0);
    audio_info(&after);
    hostile("control-atomic", mixed == -22 && after.volume == before.volume && after.muted == before.muted, mixed);

    /* And a valid call still works afterwards. */
    long applied = tiger_syscall(TIGER_SYS_AUDIO_CONTROL, 70, 0, 0, 0);
    hostile("control-ok", applied == 70, applied);
}

/* Q15 sine rotation: x,y start at the unit circle; each step rotates by
 * 2*pi*f/rate. Amplitude is scaled to a quarter of full scale. */
static int sine_q15(long *x, long *y, long k)
{
    long next_x = *x - ((k * *y) >> 15);
    long next_y = *y + ((k * next_x) >> 15);
    *x = next_x;
    *y = next_y;
    return (int)(next_y >> 2);
}

int main(int argc, char **argv)
{
    int seconds = argc > 1 ? atoi(argv[1]) : 1;
    int frequency = argc > 2 ? atoi(argv[2]) : 440;
    if (seconds <= 0 || seconds > 30) {
        fprintf(stderr, "tone: seconds must be in 1..30\n");
        return 2;
    }
    if (frequency <= 0 || frequency >= TIGER_AUDIO_RATE / 2) {
        fprintf(stderr, "tone: frequency must be in 1..%d\n", TIGER_AUDIO_RATE / 2);
        return 2;
    }

    struct tiger_audio_info info;
    if (audio_info(&info) != 0) {
        fprintf(stderr, "tone: no audio device (%s)\n", strerror(errno));
        return 1;
    }
    if (!info.present) {
        printf("tone: FAIL no-device\n");
        return 1;
    }
    check_audio_api();
    printf("tone: hostile done failures=%d\n", hostile_failures);
    if (hostile_failures) {
        return 1;
    }
    printf("tone: device %u Hz %u ch, volume %u%%%s\n", info.rate, info.channels, info.volume,
           info.muted ? " muted" : "");

    const long rate = (long)info.rate;
    const long total = (long)seconds * rate;
    /* The rotation per sample is 2*pi*f/rate, which the quadrature oscillator
     * needs as 2*sin(pi*f/rate). In Q15 that is (2*pi*32768) * f / rate; the
     * small-angle identity is exact to within 0.02% at these ratios. */
    const long k = (205887L * (long)frequency) / rate;
    long x = 32767, y = 0;
    const long fade = rate / 200; /* 5 ms */
    long done = 0;
    unsigned long starved = 0;

    printf("tone: START %d Hz for %ld frames at %ld Hz\n", frequency, total, rate);
    while (done < total) {
        long count = total - done > FRAMES_PER_BLOCK ? FRAMES_PER_BLOCK : total - done;
        for (long frame = 0; frame < count; frame++) {
            int sample = sine_q15(&x, &y, k);
            long position = done + frame;
            if (position < fade) {
                sample = sample * (int)position / (int)fade;
            } else if (position > total - fade) {
                long left = total - position;
                sample = sample * (int)(left < 0 ? 0 : left) / (int)fade;
            }
            block[frame * 2] = (short)sample;
            block[frame * 2 + 1] = (short)sample;
        }
        size_t bytes = (size_t)count * TIGER_AUDIO_FRAME_BYTES;
        size_t sent = 0;
        while (sent < bytes) {
            long accepted = audio_write((unsigned char *)block + sent, bytes - sent);
            if (accepted < 0) {
                fprintf(stderr, "tone: write failed: %s\n", strerror(errno));
                return 1;
            }
            if (accepted == 0) {
                /* Ring full: let the device drain, then continue. */
                starved++;
                usleep(2000);
                continue;
            }
            sent += (size_t)accepted;
        }
        done += count;
    }
    printf("tone: DONE frames=%ld waits=%lu\n", done, starved);

    /* The device keeps playing what is still queued after this process's last
     * write, and shutting the machine down now would cut the end of the tone off
     * the recording. Two seconds covers the codec's window and the mixer ring at
     * the device's own rate. */
    usleep(2000000);
    struct tiger_audio_info after;
    /* Let the mixer report what the device actually consumed, which is what
     * /sys/audio shows and what the audio test inspects. */
    if (audio_info(&after) == 0) {
        printf("tone: STATUS played=%u starved=%u queued=%u\n", after.played_frames, after.starved_frames,
               after.queued_frames);
    }
    return 0;
}
