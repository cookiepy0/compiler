#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>

__attribute__((noinline)) static __m128i multiply(__m128i left, __m128i right) {
    __asm__ volatile("pmulld %1, %0" : "+x"(left) : "x"(right));
    return left;
}

__attribute__((noinline)) static __m128i blend(__m128i left, __m128i right,
                                                __m128i mask) {
    __asm__ volatile("movdqa %1, %%xmm0\n\tpblendvb %2, %0"
                     : "+x"(left)
                     : "x"(mask), "x"(right)
                     : "xmm0");
    return left;
}

int main(int argc, char **argv) {
    uint32_t left[4] = {
        0xfffffff0u + (uint32_t)argc,
        0x80000000u + (uint32_t)argc,
        0x12345678u + (uint32_t)argc,
        0x87654321u + (uint32_t)argc,
    };
    uint32_t right[4] = {
        17u + (uint32_t)argc,
        3u + (uint32_t)argc,
        0x10203040u + (uint32_t)argc,
        0xfedcba98u + (uint32_t)argc,
    };
    uint8_t mask[16];
    for (unsigned i = 0; i < 16; ++i) {
        mask[i] = (uint8_t)((i + (unsigned)argc) % 3 == 0 ? 0x80 : 0x7f);
    }

    __m128i a = _mm_loadu_si128((const __m128i *)left);
    __m128i b = _mm_loadu_si128((const __m128i *)right);
    __m128i m = _mm_loadu_si128((const __m128i *)mask);
    __m128i product = multiply(a, b);
    __m128i blended_value = blend(a, b, m);

    uint32_t products[4];
    uint8_t blended[16];
    _mm_storeu_si128((__m128i *)products, product);
    _mm_storeu_si128((__m128i *)blended, blended_value);
    fwrite(products, sizeof(products), 1, stdout);
    fwrite(blended, sizeof(blended), 1, stdout);
    (void)argv;
    return 0;
}
