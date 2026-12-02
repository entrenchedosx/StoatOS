/*
 * stoat-hash - SHA-256/SHA-512 digests and manifest verification.
 *
 * Written for StoatOS. The interface follows the practice of the GNU
 * coreutils sha256sum/sha512sum tools (digest, two spaces, filename), but
 * this is an independent implementation of the hash functions from FIPS
 * 180-4 and of the manifest parser. No coreutils code is copied.
 *
 * Copyright (c) 2026 StoatOS contributors. MIT licensed; see LICENSE.
 */

#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define BUFFER_SIZE (64 * 1024)
#define MANIFEST_LINE 4096

static int hex_digit(int c)
{
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

static void hex_out(char *out, const unsigned char *bytes, size_t length)
{
    static const char digits[] = "0123456789abcdef";
    for (size_t i = 0; i < length; i++) {
        out[i * 2] = digits[bytes[i] >> 4];
        out[i * 2 + 1] = digits[bytes[i] & 15];
    }
    out[length * 2] = '\0';
}

/* ---------------------------------------------------------------- SHA-256 */

typedef struct {
    uint32_t state[8];
    uint64_t total;
    unsigned char block[64];
    size_t used;
} sha256_ctx;

static const uint32_t sha256_k[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
};

static uint32_t rotr32(uint32_t x, unsigned n) { return (x >> n) | (x << (32 - n)); }

static void sha256_compress(sha256_ctx *ctx, const unsigned char *block)
{
    uint32_t w[64];
    for (int i = 0; i < 16; i++) {
        w[i] = ((uint32_t)block[i * 4] << 24) | ((uint32_t)block[i * 4 + 1] << 16) |
               ((uint32_t)block[i * 4 + 2] << 8) | block[i * 4 + 3];
    }
    for (int i = 16; i < 64; i++) {
        uint32_t s0 = rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >> 3);
        uint32_t s1 = rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint32_t a = ctx->state[0], b = ctx->state[1], c = ctx->state[2], d = ctx->state[3];
    uint32_t e = ctx->state[4], f = ctx->state[5], g = ctx->state[6], h = ctx->state[7];
    for (int i = 0; i < 64; i++) {
        uint32_t s1 = rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25);
        uint32_t ch = (e & f) ^ (~e & g);
        uint32_t temp1 = h + s1 + ch + sha256_k[i] + w[i];
        uint32_t s0 = rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22);
        uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint32_t temp2 = s0 + maj;
        h = g;
        g = f;
        f = e;
        e = d + temp1;
        d = c;
        c = b;
        b = a;
        a = temp1 + temp2;
    }
    ctx->state[0] += a; ctx->state[1] += b; ctx->state[2] += c; ctx->state[3] += d;
    ctx->state[4] += e; ctx->state[5] += f; ctx->state[6] += g; ctx->state[7] += h;
}

static void sha256_init(sha256_ctx *ctx)
{
    static const uint32_t initial[8] = {
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    };
    memcpy(ctx->state, initial, sizeof initial);
    ctx->total = 0;
    ctx->used = 0;
}

static void sha256_update(sha256_ctx *ctx, const unsigned char *data, size_t length)
{
    ctx->total += length;
    while (length > 0) {
        size_t take = 64 - ctx->used;
        if (take > length) take = length;
        memcpy(ctx->block + ctx->used, data, take);
        ctx->used += take;
        data += take;
        length -= take;
        if (ctx->used == 64) {
            sha256_compress(ctx, ctx->block);
            ctx->used = 0;
        }
    }
}

static void sha256_final(sha256_ctx *ctx, unsigned char out[32])
{
    uint64_t bits = ctx->total * 8;
    ctx->block[ctx->used++] = 0x80;
    if (ctx->used > 56) {
        while (ctx->used < 64) ctx->block[ctx->used++] = 0;
        sha256_compress(ctx, ctx->block);
        ctx->used = 0;
    }
    while (ctx->used < 56) ctx->block[ctx->used++] = 0;
    for (int i = 0; i < 8; i++) ctx->block[56 + i] = (unsigned char)(bits >> (56 - i * 8));
    sha256_compress(ctx, ctx->block);
    for (int i = 0; i < 8; i++) {
        out[i * 4] = (unsigned char)(ctx->state[i] >> 24);
        out[i * 4 + 1] = (unsigned char)(ctx->state[i] >> 16);
        out[i * 4 + 2] = (unsigned char)(ctx->state[i] >> 8);
        out[i * 4 + 3] = (unsigned char)ctx->state[i];
    }
}

/* ---------------------------------------------------------------- SHA-512 */

typedef struct {
    uint64_t state[8];
    uint64_t total;
    unsigned char block[128];
    size_t used;
} sha512_ctx;

static const uint64_t sha512_k[80] = {
    0x428a2f98d728ae22ULL, 0x7137449123ef65cdULL, 0xb5c0fbcfec4d3b2fULL, 0xe9b5dba58189dbbcULL,
    0x3956c25bf348b538ULL, 0x59f111f1b605d019ULL, 0x923f82a4af194f9bULL, 0xab1c5ed5da6d8118ULL,
    0xd807aa98a3030242ULL, 0x12835b0145706fbeULL, 0x243185be4ee4b28cULL, 0x550c7dc3d5ffb4e2ULL,
    0x72be5d74f27b896fULL, 0x80deb1fe3b1696b1ULL, 0x9bdc06a725c71235ULL, 0xc19bf174cf692694ULL,
    0xe49b69c19ef14ad2ULL, 0xefbe4786384f25e3ULL, 0x0fc19dc68b8cd5b5ULL, 0x240ca1cc77ac9c65ULL,
    0x2de92c6f592b0275ULL, 0x4a7484aa6ea6e483ULL, 0x5cb0a9dcbd41fbd4ULL, 0x76f988da831153b5ULL,
    0x983e5152ee66dfabULL, 0xa831c66d2db43210ULL, 0xb00327c898fb213fULL, 0xbf597fc7beef0ee4ULL,
    0xc6e00bf33da88fc2ULL, 0xd5a79147930aa725ULL, 0x06ca6351e003826fULL, 0x142929670a0e6e70ULL,
    0x27b70a8546d22ffcULL, 0x2e1b21385c26c926ULL, 0x4d2c6dfc5ac42aedULL, 0x53380d139d95b3dfULL,
    0x650a73548baf63deULL, 0x766a0abb3c77b2a8ULL, 0x81c2c92e47edaee6ULL, 0x92722c851482353bULL,
    0xa2bfe8a14cf10364ULL, 0xa81a664bbc423001ULL, 0xc24b8b70d0f89791ULL, 0xc76c51a30654be30ULL,
    0xd192e819d6ef5218ULL, 0xd69906245565a910ULL, 0xf40e35855771202aULL, 0x106aa07032bbd1b8ULL,
    0x19a4c116b8d2d0c8ULL, 0x1e376c085141ab53ULL, 0x2748774cdf8eeb99ULL, 0x34b0bcb5e19b48a8ULL,
    0x391c0cb3c5c95a63ULL, 0x4ed8aa4ae3418acbULL, 0x5b9cca4f7763e373ULL, 0x682e6ff3d6b2b8a3ULL,
    0x748f82ee5defb2fcULL, 0x78a5636f43172f60ULL, 0x84c87814a1f0ab72ULL, 0x8cc702081a6439ecULL,
    0x90befffa23631e28ULL, 0xa4506cebde82bde9ULL, 0xbef9a3f7b2c67915ULL, 0xc67178f2e372532bULL,
    0xca273eceea26619cULL, 0xd186b8c721c0c207ULL, 0xeada7dd6cde0eb1eULL, 0xf57d4f7fee6ed178ULL,
    0x06f067aa72176fbaULL, 0x0a637dc5a2c898a6ULL, 0x113f9804bef90daeULL, 0x1b710b35131c471bULL,
    0x28db77f523047d84ULL, 0x32caab7b40c72493ULL, 0x3c9ebe0a15c9bebcULL, 0x431d67c49c100d4cULL,
    0x4cc5d4becb3e42b6ULL, 0x597f299cfc657e2aULL, 0x5fcb6fab3ad6faecULL, 0x6c44198c4a475817ULL,
};

static uint64_t rotr64(uint64_t x, unsigned n) { return (x >> n) | (x << (64 - n)); }

static void sha512_compress(sha512_ctx *ctx, const unsigned char *block)
{
    uint64_t w[80];
    for (int i = 0; i < 16; i++) {
        uint64_t value = 0;
        for (int j = 0; j < 8; j++) value = (value << 8) | block[i * 8 + j];
        w[i] = value;
    }
    for (int i = 16; i < 80; i++) {
        uint64_t s0 = rotr64(w[i - 15], 1) ^ rotr64(w[i - 15], 8) ^ (w[i - 15] >> 7);
        uint64_t s1 = rotr64(w[i - 2], 19) ^ rotr64(w[i - 2], 61) ^ (w[i - 2] >> 6);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint64_t a = ctx->state[0], b = ctx->state[1], c = ctx->state[2], d = ctx->state[3];
    uint64_t e = ctx->state[4], f = ctx->state[5], g = ctx->state[6], h = ctx->state[7];
    for (int i = 0; i < 80; i++) {
        uint64_t s1 = rotr64(e, 14) ^ rotr64(e, 18) ^ rotr64(e, 41);
        uint64_t ch = (e & f) ^ (~e & g);
        uint64_t temp1 = h + s1 + ch + sha512_k[i] + w[i];
        uint64_t s0 = rotr64(a, 28) ^ rotr64(a, 34) ^ rotr64(a, 39);
        uint64_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint64_t temp2 = s0 + maj;
        h = g;
        g = f;
        f = e;
        e = d + temp1;
        d = c;
        c = b;
        b = a;
        a = temp1 + temp2;
    }
    ctx->state[0] += a; ctx->state[1] += b; ctx->state[2] += c; ctx->state[3] += d;
    ctx->state[4] += e; ctx->state[5] += f; ctx->state[6] += g; ctx->state[7] += h;
}

static void sha512_init(sha512_ctx *ctx)
{
    static const uint64_t initial[8] = {
        0x6a09e667f3bcc908ULL, 0xbb67ae8584caa73bULL, 0x3c6ef372fe94f82bULL, 0xa54ff53a5f1d36f1ULL,
        0x510e527fade682d1ULL, 0x9b05688c2b3e6c1fULL, 0x1f83d9abfb41bd6bULL, 0x5be0cd19137e2179ULL,
    };
    memcpy(ctx->state, initial, sizeof initial);
    ctx->total = 0;
    ctx->used = 0;
}

static void sha512_update(sha512_ctx *ctx, const unsigned char *data, size_t length)
{
    ctx->total += length;
    while (length > 0) {
        size_t take = 128 - ctx->used;
        if (take > length) take = length;
        memcpy(ctx->block + ctx->used, data, take);
        ctx->used += take;
        data += take;
        length -= take;
        if (ctx->used == 128) {
            sha512_compress(ctx, ctx->block);
            ctx->used = 0;
        }
    }
}

static void sha512_final(sha512_ctx *ctx, unsigned char out[64])
{
    uint64_t bits_hi = ctx->total >> 61;
    uint64_t bits_lo = ctx->total << 3;
    ctx->block[ctx->used++] = 0x80;
    if (ctx->used > 112) {
        while (ctx->used < 128) ctx->block[ctx->used++] = 0;
        sha512_compress(ctx, ctx->block);
        ctx->used = 0;
    }
    while (ctx->used < 112) ctx->block[ctx->used++] = 0;
    for (int i = 0; i < 8; i++) ctx->block[112 + i] = (unsigned char)(bits_hi >> (56 - i * 8));
    for (int i = 0; i < 8; i++) ctx->block[120 + i] = (unsigned char)(bits_lo >> (56 - i * 8));
    sha512_compress(ctx, ctx->block);
    for (int i = 0; i < 8; i++) {
        for (int j = 0; j < 8; j++) out[i * 8 + j] = (unsigned char)(ctx->state[i] >> (56 - j * 8));
    }
}

/* ------------------------------------------------------------------ files */

static int digest_file(const char *algorithm, const char *path, char *out, size_t out_size)
{
    FILE *file = fopen(path, "rb");
    unsigned char buffer[BUFFER_SIZE];
    size_t got;
    unsigned char digest[64];
    size_t length;
    if (!file) {
        fprintf(stderr, "stoat-hash: %s: %s\n", path, strerror(errno));
        return 0;
    }
    if (strcmp(algorithm, "sha512") == 0) {
        sha512_ctx ctx;
        sha512_init(&ctx);
        while ((got = fread(buffer, 1, sizeof buffer, file)) > 0) sha512_update(&ctx, buffer, got);
        sha512_final(&ctx, digest);
        length = 64;
    } else {
        sha256_ctx ctx;
        sha256_init(&ctx);
        while ((got = fread(buffer, 1, sizeof buffer, file)) > 0) sha256_update(&ctx, buffer, got);
        sha256_final(&ctx, digest);
        length = 32;
    }
    if (ferror(file)) {
        fprintf(stderr, "stoat-hash: %s: read error\n", path);
        fclose(file);
        return 0;
    }
    fclose(file);
    if (out_size < length * 2 + 1) return 0;
    hex_out(out, digest, length);
    return 1;
}

static int parse_manifest_line(char *line, const char *algorithm, char *expected,
                               char *path, size_t path_size)
{
    size_t hex_length = strcmp(algorithm, "sha512") == 0 ? 128 : 64;
    char *at = line;
    while (*at == ' ' || *at == '\t') at++;
    if (*at == '\0' || *at == '\n' || *at == '\r' || *at == '#') return 0;
    for (size_t i = 0; i < hex_length; i++) {
        if (hex_digit((unsigned char)at[i]) < 0) return -1;
    }
    if (at[hex_length] != ' ' && at[hex_length] != '\t') return -1;
    memcpy(expected, at, hex_length);
    expected[hex_length] = '\0';
    at += hex_length + 1;
    if (*at == ' ' || *at == '*') at++;
    char *end = at + strlen(at);
    while (end > at && (end[-1] == '\n' || end[-1] == '\r')) *--end = '\0';
    if (*at == '\0' || (size_t)(end - at) >= path_size) return -1;
    memcpy(path, at, (size_t)(end - at) + 1);
    return 1;
}

static int check_manifest(const char *algorithm, const char *manifest)
{
    FILE *file = fopen(manifest, "rb");
    char line[MANIFEST_LINE];
    char expected[129];
    char path[MANIFEST_LINE];
    char actual[129];
    unsigned checked = 0, failed = 0;
    if (!file) {
        fprintf(stderr, "stoat-hash: %s: %s\n", manifest, strerror(errno));
        return 2;
    }
    while (fgets(line, sizeof line, file)) {
        int parsed = parse_manifest_line(line, algorithm, expected, path, sizeof path);
        if (parsed < 0) {
            fprintf(stderr, "stoat-hash: %s: malformed manifest line\n", manifest);
            failed++;
            continue;
        }
        if (parsed == 0) continue;
        checked++;
        if (!digest_file(algorithm, path, actual, sizeof actual)) {
            printf("%s: FAILED open or read\n", path);
            failed++;
            continue;
        }
        if (strcmp(actual, expected) == 0) {
            printf("%s: OK\n", path);
        } else {
            printf("%s: FAILED (expected %s, got %s)\n", path, expected, actual);
            fflush(stdout);
            fprintf(stderr, "stoat-hash: %s: expected %s, got %s\n", path, expected, actual);
            failed++;
        }
    }
    fclose(file);
    if (checked == 0 && failed == 0) {
        fprintf(stderr, "stoat-hash: %s: no usable manifest entries\n", manifest);
        return 2;
    }
    if (failed) {
        fprintf(stderr, "stoat-hash: WARNING: %u computed checksum%s did NOT match\n",
                failed, failed == 1 ? "" : "s");
        return 1;
    }
    return 0;
}

static void usage(FILE *out)
{
    fputs("Usage: stoat-hash [-a sha256|sha512] FILE...\n"
          "       stoat-hash [-a sha256|sha512] -c MANIFEST\n"
          "       stoat-hash [-a sha256|sha512] --compare FILE FILE\n"
          "\n"
          "Print a digest and two spaces before each filename. Redirect the output\n"
          "to a manifest and verify it later with -c. A mismatched or unreadable\n"
          "file prints FAILED and the exit status is 1.\n"
          "\n"
          "  -a ALGORITHM  sha256 (default) or sha512\n"
          "  -c MANIFEST   verify every entry against the named files\n"
          "  --compare     compare two files; print MATCH or MISMATCH\n"
          "  --version     print the version and exit\n"
          "  -h, --help    print this help\n", out);
}

int main(int argc, char **argv)
{
    const char *algorithm = "sha256";
    const char *check = NULL;
    const char *compare[2] = { NULL, NULL };
    int files = 0;
    int attempted = 0;
    int status = 0;
    char first[129], second[129];

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "-h") == 0 || strcmp(argv[i], "--help") == 0) {
            usage(stdout);
            return 0;
        }
        if (strcmp(argv[i], "--version") == 0) {
            puts("stoat-hash 1.0.0");
            return 0;
        }
        if (strcmp(argv[i], "-a") == 0) {
            if (++i >= argc || (strcmp(argv[i], "sha256") != 0 && strcmp(argv[i], "sha512") != 0)) {
                fputs("stoat-hash: -a needs sha256 or sha512\n", stderr);
                return 2;
            }
            algorithm = argv[i];
            continue;
        }
        if (strcmp(argv[i], "-c") == 0) {
            if (++i >= argc || check) {
                fputs("stoat-hash: -c needs one manifest\n", stderr);
                return 2;
            }
            check = argv[i];
            continue;
        }
        if (strcmp(argv[i], "--compare") == 0) {
            if (i + 2 >= argc || compare[0]) {
                fputs("stoat-hash: --compare needs two files\n", stderr);
                return 2;
            }
            compare[0] = argv[++i];
            compare[1] = argv[++i];
            continue;
        }
        if (argv[i][0] == '-') {
            fprintf(stderr, "stoat-hash: unknown option %s\n", argv[i]);
            usage(stderr);
            return 2;
        }
        if (check || compare[0]) {
            fputs("stoat-hash: files cannot be combined with -c or --compare\n", stderr);
            return 2;
        }
        attempted++;
        if (!digest_file(algorithm, argv[i], first, sizeof first)) {
            status = 1;
            continue;
        }
        printf("%s  %s\n", first, argv[i]);
        files++;
    }

    if (check) {
        if (files || compare[0]) {
            fputs("stoat-hash: -c cannot be combined with files or --compare\n", stderr);
            return 2;
        }
        return check_manifest(algorithm, check);
    }
    if (compare[0]) {
        if (!digest_file(algorithm, compare[0], first, sizeof first) ||
            !digest_file(algorithm, compare[1], second, sizeof second)) {
            return 2;
        }
        if (strcmp(first, second) == 0) {
            printf("MATCH  %s\n", first);
            return 0;
        }
        printf("MISMATCH  %s  %s\n", first, second);
        return 1;
    }
    if (attempted == 0) {
        usage(stderr);
        return 2;
    }
    return status;
}
