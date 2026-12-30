#include <nmmintrin.h>
#include <stdint.h>
#include <stdio.h>

__attribute__((noinline)) static __m128i blend_words(__m128i left,
                                                      __m128i right) {
    return _mm_blend_epi16(left, right, 0x55);
}

__attribute__((noinline)) static uint64_t crc_words(uint64_t seed,
                                                     uint64_t value) {
    return _mm_crc32_u64(seed, value);
}

__attribute__((noinline)) static int compare_words(__m128i left,
                                                    __m128i right) {
    return _mm_cmpestri(left, 4, right, 4,
                        _SIDD_CMP_EQUAL_EACH | _SIDD_POSITIVE_POLARITY |
                            _SIDD_LEAST_SIGNIFICANT);
}

int main(int argc, char **argv) {
    (void)argv;
    const __m128i left = _mm_setr_epi16((short)argc, 2, 3, 4, 5, 6, 7, 8);
    const __m128i right =
        _mm_setr_epi16(9, (short)(10 + argc), 11, 12, 13, 14, 15, 16);
    const __m128i blended = blend_words(left, right);
    const uint64_t blend_sum =
        (uint64_t)_mm_extract_epi16(blended, 0) +
        _mm_extract_epi16(blended, 1) +
        _mm_extract_epi16(blended, 2) +
        _mm_extract_epi16(blended, 3);
    const uint64_t crc = crc_words(0x12345678, 0xabcdef0123456789);
    const int index = compare_words(left, right);
    printf("%llu:%llu:%d\n", (unsigned long long)blend_sum,
           (unsigned long long)crc, index);
    return 0;
}
