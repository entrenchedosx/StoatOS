/*
 * stoat-fuzz - deterministic PNG-aware mutation fuzzer for StoatOS.
 *
 * Parses the PNG chunk structure, applies one documented mutation selected by
 * a numeric seed, and writes the result. The same seed and input always
 * produce the same output, so a failing case is reproducible. This is an
 * original implementation; Radamsa and AFL are credited as practice
 * inspirations, not as copied sources.
 *
 * Copyright (c) 2026 StoatOS contributors. MIT licensed; see LICENSE.
 */

#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MAX_INPUT (16u * 1024u * 1024u)

static const unsigned char png_signature[8] = { 0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n' };

static uint32_t be32(const unsigned char *p)
{
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | p[3];
}

static void put32(unsigned char *p, uint32_t value)
{
    p[0] = (unsigned char)(value >> 24);
    p[1] = (unsigned char)(value >> 16);
    p[2] = (unsigned char)(value >> 8);
    p[3] = (unsigned char)value;
}

static uint64_t next_random(uint64_t *state)
{
    uint64_t value = *state;
    value ^= value >> 12;
    value ^= value << 25;
    value ^= value >> 27;
    *state = value;
    return value * 2685821657736338717ULL;
}

static void usage(FILE *out)
{
    fputs("Usage: stoat-fuzz --seed FILE --out FILE [options]\n"
          "\n"
          "Parse a PNG seed and write one deterministic mutation. The mutated\n"
          "file is intended for a validator such as pngcheck.\n"
          "\n"
          "  --seed FILE       valid PNG input\n"
          "  --out FILE        mutated output\n"
          "  --seed-number N   mutation seed (default 1); same seed, same bytes\n"
          "  --strategy NAME   crc (default), data, length or truncate\n"
          "  --version         print the version and exit\n"
          "  -h, --help        print this help\n"
          "\n"
          "Strategies:\n"
          "  crc       flip one bit in the IDAT chunk CRC\n"
          "  data      flip one byte in the IDAT compressed data\n"
          "  length    increase the IDAT chunk length by one\n"
          "  truncate  cut the file inside IDAT data\n", out);
}

int main(int argc, char **argv)
{
    const char *seed_path = NULL;
    const char *out_path = NULL;
    const char *strategy = "crc";
    uint64_t seed_number = 1;
    unsigned char *data = NULL;
    unsigned char *output = NULL;
    long length;
    FILE *file;
    size_t idat_start = 0, idat_length = 0;
    size_t output_length;
    int found_idat = 0;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "-h") == 0 || strcmp(argv[i], "--help") == 0) {
            usage(stdout);
            return 0;
        }
        if (strcmp(argv[i], "--version") == 0) {
            puts("stoat-fuzz 1.0.0");
            return 0;
        }
        if (strcmp(argv[i], "--seed") == 0) {
            if (++i >= argc) {
                fputs("stoat-fuzz: --seed needs a file\n", stderr);
                return 2;
            }
            seed_path = argv[i];
            continue;
        }
        if (strcmp(argv[i], "--out") == 0) {
            if (++i >= argc) {
                fputs("stoat-fuzz: --out needs a file\n", stderr);
                return 2;
            }
            out_path = argv[i];
            continue;
        }
        if (strcmp(argv[i], "--seed-number") == 0) {
            char *end = NULL;
            if (++i >= argc) {
                fputs("stoat-fuzz: --seed-number needs a value\n", stderr);
                return 2;
            }
            errno = 0;
            seed_number = strtoull(argv[i], &end, 10);
            if (errno || !end || *end) {
                fputs("stoat-fuzz: --seed-number must be a decimal integer\n", stderr);
                return 2;
            }
            continue;
        }
        if (strcmp(argv[i], "--strategy") == 0) {
            if (++i >= argc) {
                fputs("stoat-fuzz: --strategy needs a name\n", stderr);
                return 2;
            }
            strategy = argv[i];
            continue;
        }
        fprintf(stderr, "stoat-fuzz: unknown option %s\n", argv[i]);
        usage(stderr);
        return 2;
    }
    if (!seed_path || !out_path) {
        usage(stderr);
        return 2;
    }

    file = fopen(seed_path, "rb");
    if (!file) {
        fprintf(stderr, "stoat-fuzz: %s: %s\n", seed_path, strerror(errno));
        return 2;
    }
    if (fseek(file, 0, SEEK_END) != 0 || (length = ftell(file)) < 0 || fseek(file, 0, SEEK_SET) != 0) {
        fprintf(stderr, "stoat-fuzz: %s: cannot determine size\n", seed_path);
        fclose(file);
        return 2;
    }
    if (length < 8 || (unsigned long)length > MAX_INPUT) {
        fprintf(stderr, "stoat-fuzz: %s: input must be between 8 bytes and %u bytes\n", seed_path, MAX_INPUT);
        fclose(file);
        return 2;
    }
    data = malloc((size_t)length);
    if (!data) {
        fclose(file);
        return 2;
    }
    if (fread(data, 1, (size_t)length, file) != (size_t)length) {
        fprintf(stderr, "stoat-fuzz: %s: short read\n", seed_path);
        free(data);
        fclose(file);
        return 2;
    }
    fclose(file);
    if (memcmp(data, png_signature, sizeof png_signature) != 0) {
        fprintf(stderr, "stoat-fuzz: %s: not a PNG (bad signature)\n", seed_path);
        free(data);
        return 2;
    }

    size_t at = 8;
    while (at + 12 <= (size_t)length) {
        uint32_t chunk_length = be32(data + at);
        if (chunk_length > (size_t)length - at - 12) {
            fprintf(stderr, "stoat-fuzz: %s: chunk at %zu is longer than the file\n", seed_path, at);
            free(data);
            return 2;
        }
        if (memcmp(data + at + 4, "IDAT", 4) == 0) {
            idat_start = at;
            idat_length = chunk_length;
            found_idat = 1;
            break;
        }
        at += 12 + chunk_length;
    }
    if (!found_idat) {
        fprintf(stderr, "stoat-fuzz: %s: no IDAT chunk\n", seed_path);
        free(data);
        return 2;
    }
    if (idat_length == 0) {
        fprintf(stderr, "stoat-fuzz: %s: empty IDAT chunk\n", seed_path);
        free(data);
        return 2;
    }

    if (strcmp(strategy, "crc") != 0 && strcmp(strategy, "data") != 0 &&
        strcmp(strategy, "length") != 0 && strcmp(strategy, "truncate") != 0) {
        fprintf(stderr, "stoat-fuzz: unknown strategy %s\n", strategy);
        free(data);
        return 2;
    }

    uint64_t state = seed_number ? seed_number : 1;
    uint64_t choice = next_random(&state);
    output = malloc((size_t)length);
    if (!output) {
        free(data);
        return 2;
    }
    memcpy(output, data, (size_t)length);
    output_length = (size_t)length;

    if (strcmp(strategy, "crc") == 0) {
        size_t crc = idat_start + 8 + idat_length;
        output[crc + (size_t)(choice % 4)] ^= (unsigned char)(1u << (choice % 8));
    } else if (strcmp(strategy, "data") == 0) {
        size_t position = idat_start + 8 + (size_t)(choice % idat_length);
        output[position] ^= (unsigned char)(1u << ((choice >> 8) % 8));
    } else if (strcmp(strategy, "length") == 0) {
        uint32_t changed = (uint32_t)idat_length + 1;
        put32(output + idat_start, changed);
    } else {
        size_t cut = idat_start + 8 + (size_t)(choice % idat_length);
        output_length = cut;
    }

    file = fopen(out_path, "wb");
    if (!file) {
        fprintf(stderr, "stoat-fuzz: %s: %s\n", out_path, strerror(errno));
        free(output);
        free(data);
        return 2;
    }
    if (fwrite(output, 1, output_length, file) != output_length) {
        fprintf(stderr, "stoat-fuzz: %s: write failed\n", out_path);
        fclose(file);
        free(output);
        free(data);
        return 2;
    }
    fclose(file);
    printf("stoat-fuzz: strategy=%s seed=%llu wrote %s (%zu bytes)\n",
           strategy, (unsigned long long)seed_number, out_path, output_length);
    free(output);
    free(data);
    return 0;
}
