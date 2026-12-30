#include <smmintrin.h>
#include <stdint.h>
#include <stdio.h>

__attribute__((noinline)) static __m128 insert_scalar(__m128 dest, __m128 src) {
    __asm__ volatile("insertps $0, %1, %0" : "+x"(dest) : "x"(src));
    return dest;
}

__attribute__((noinline)) static __m128 blend_ps_all(__m128 dest, __m128 src) {
    __asm__ volatile("blendps $0x0f, %1, %0" : "+x"(dest) : "x"(src));
    return dest;
}

__attribute__((noinline)) static __m128 blend_ps_none(__m128 dest, __m128 src) {
    __asm__ volatile("blendps $0, %1, %0" : "+x"(dest) : "x"(src));
    return dest;
}

__attribute__((noinline)) static __m128 blend_pd_all(__m128 dest, __m128 src) {
    __asm__ volatile("blendpd $3, %1, %0" : "+x"(dest) : "x"(src));
    return dest;
}

__attribute__((noinline)) static __m128i blend_words_all(__m128i dest,
                                                          __m128i src) {
    __asm__ volatile("pblendw $0xff, %1, %0" : "+x"(dest) : "x"(src));
    return dest;
}

__attribute__((noinline)) static __m128i blend_words_none(__m128i dest,
                                                           __m128i src) {
    __asm__ volatile("pblendw $0, %1, %0" : "+x"(dest) : "x"(src));
    return dest;
}

__attribute__((noinline)) static uint32_t extract_dword(__m128i value) {
    uint32_t result;
    __asm__ volatile("pextrd $0, %1, %0" : "=r"(result) : "x"(value));
    return result;
}

__attribute__((noinline)) static uint64_t extract_qword(__m128i value) {
    uint64_t result;
    __asm__ volatile("pextrq $0, %1, %0" : "=r"(result) : "x"(value));
    return result;
}

__attribute__((noinline)) static uint32_t extract_float(__m128 value) {
    uint32_t result;
    __asm__ volatile("extractps $0, %1, %0" : "=r"(result) : "x"(value));
    return result;
}

int main(void) {
    const __m128 floats_a = _mm_setr_ps(1.0f, 2.0f, 3.0f, 4.0f);
    const __m128 floats_b = _mm_setr_ps(5.0f, 6.0f, 7.0f, 8.0f);
    const __m128i ints_a = _mm_setr_epi32(0x12345678, 2, 3, 4);
    const __m128i ints_b = _mm_setr_epi32(5, 6, 7, 8);
    __m128 outputs[4] = {
        insert_scalar(floats_a, floats_b),
        blend_ps_all(floats_a, floats_b),
        blend_ps_none(floats_a, floats_b),
        blend_pd_all(floats_a, floats_b),
    };
    __m128i words[2] = {
        blend_words_all(ints_a, ints_b),
        blend_words_none(ints_a, ints_b),
    };
    const uint64_t extracted_qword = extract_qword(ints_a);
    uint32_t result[3] = {
        extract_dword(ints_a),
        (uint32_t)extracted_qword + (uint32_t)(extracted_qword >> 32),
        extract_float(floats_a),
    };
    uint32_t checksum = 0;
    for (unsigned i = 0; i < sizeof(outputs); ++i) {
        checksum = checksum * 33 + ((uint8_t *)outputs)[i];
    }
    for (unsigned i = 0; i < sizeof(words); ++i) {
        checksum = checksum * 33 + ((uint8_t *)words)[i];
    }
    for (unsigned i = 0; i < 3; ++i) {
        checksum = checksum * 33 + result[i];
    }
    printf("%u\n", checksum);
    return 0;
}
