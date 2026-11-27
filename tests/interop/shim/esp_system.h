#pragma once
#include <cstdint>
// Deliberately deterministic host stub; does not test the ESP32 RNG.
inline uint32_t esp_random() { return 0x12345678; }
