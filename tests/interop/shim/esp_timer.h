#pragma once
#include <cstdint>
// Deliberately controlled host stub; does not test the ESP32 clock.
inline int64_t serialrenderTestMicros = 123456;
inline int64_t esp_timer_get_time() { return serialrenderTestMicros; }
