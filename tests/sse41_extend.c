#include <smmintrin.h>
#include <stdint.h>
#include <stdio.h>

#define EXTENSION(name, intrinsic)                                             \
    __attribute__((noinline)) static __m128i name(__m128i value) {             \
        return intrinsic(value);                                               \
    }

EXTENSION(sx_bw, _mm_cvtepi8_epi16)
EXTENSION(sx_bd, _mm_cvtepi8_epi32)
EXTENSION(sx_bq, _mm_cvtepi8_epi64)
EXTENSION(sx_wd, _mm_cvtepi16_epi32)
EXTENSION(sx_wq, _mm_cvtepi16_epi64)
EXTENSION(sx_dq, _mm_cvtepi32_epi64)
EXTENSION(zx_bw, _mm_cvtepu8_epi16)
EXTENSION(zx_bd, _mm_cvtepu8_epi32)
EXTENSION(zx_bq, _mm_cvtepu8_epi64)
EXTENSION(zx_wd, _mm_cvtepu16_epi32)
EXTENSION(zx_wq, _mm_cvtepu16_epi64)
EXTENSION(zx_dq, _mm_cvtepu32_epi64)

typedef __m128i (*extension_fn)(__m128i);

int main(void) {
    const __m128i input = _mm_setr_epi8(-128, -1, 0, 1, 2, 127, 42, -42,
                                        7, 8, 9, 10, 11, 12, 13, 14);
    const extension_fn functions[] = {
        sx_bw, sx_bd, sx_bq, sx_wd, sx_wq, sx_dq,
        zx_bw, zx_bd, zx_bq, zx_wd, zx_wq, zx_dq,
    };
    uint64_t checksum = 0;
    for (unsigned f = 0; f < sizeof(functions) / sizeof(functions[0]); ++f) {
        int32_t lanes[4] = {0};
        const __m128i result = functions[f](input);
        _mm_storeu_si128((__m128i *)lanes, result);
        printf("%u:", f);
        for (unsigned i = 0; i < 4; ++i) {
            checksum = checksum * 131 + (uint32_t)lanes[i];
            printf("%s%d", i ? "," : "", lanes[i]);
        }
        putchar('\n');
    }
    fprintf(stderr, "%llu\n", (unsigned long long)checksum);
    return 0;
}
