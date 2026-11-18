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
