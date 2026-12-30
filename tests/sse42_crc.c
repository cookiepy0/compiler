#include <nmmintrin.h>
#include <stdint.h>
#include <stdio.h>

__attribute__((noinline)) static uint32_t crc_byte(uint32_t crc,
                                                    uint8_t value) {
    return _mm_crc32_u8(crc, value);
}

__attribute__((noinline)) static uint32_t crc_word(uint32_t crc,
                                                    uint16_t value) {
    return _mm_crc32_u16(crc, value);
}

__attribute__((noinline)) static uint32_t crc_dword(uint32_t crc,
                                                     uint32_t value) {
    return _mm_crc32_u32(crc, value);
}

__attribute__((noinline)) static uint64_t crc_qword(uint64_t crc,
                                                     uint64_t value) {
    return _mm_crc32_u64(crc, value);
}

__attribute__((noinline)) static uint32_t crc_high_registers(uint32_t crc,
                                                              uint32_t value) {
    __asm__ volatile("mov %1, %%r8d\n\t"
                     "mov %0, %%r9d\n\t"
                     "crc32l %%r8d, %%r9d\n\t"
                     "mov %%r9d, %0"
                     : "+r"(crc)
                     : "r"(value)
                     : "r8", "r9");
    return crc;
}

__attribute__((noinline)) static uint64_t crc_qword_high_registers(uint64_t crc,
                                                                   uint64_t value) {
    __asm__ volatile("mov %1, %%r8\n\t"
                     "mov %0, %%r9\n\t"
                     "crc32q %%r8, %%r9\n\t"
                     "mov %%r9, %0"
                     : "+r"(crc)
                     : "r"(value)
                     : "r8", "r9");
    return crc;
}

int main(void) {
    uint64_t result = crc_byte(0x12345678, 0x81);
    result = result * 33 + crc_word(0x89abcdef, 0xfedc);
    result = result * 33 + crc_dword(0x10203040, 0x87654321);
    result = result * 33 + crc_qword(0x11223344, 0x8877665544332211);
    result = result * 33 + crc_high_registers(0x55667788, 0x99aabbcc);
    result = result * 33 +
             crc_qword_high_registers(0x12345678, 0xabcdef0123456789);
    printf("%llu\n", (unsigned long long)result);
    return 0;
}
