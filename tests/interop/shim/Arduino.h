#pragma once
// Host-only stand-ins for the small Arduino surface used by Packet Device.
// No hardware, Arduino String implementation, or FreeRTOS behavior is emulated.
// String shim adapted from packet_device/rust-lib/tools/cpp/Arduino.h.
// Copyright (c) 2025 Pallob K. Gain. MIT license: see UPSTREAM-LICENSE.
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <iomanip>
#include <sstream>
#include <string>
#include <type_traits>

using SemaphoreHandle_t = void*;

class Stream {
 public:
  virtual ~Stream() = default;
  virtual int available() = 0;
  virtual int read() = 0;
  virtual size_t write(const uint8_t* bytes, size_t length) = 0;
};

class String {
  std::string value_;
 public:
  String() = default;
  String(const char* value) : value_(value ? value : "") {}
  String(const char* value, size_t length) : value_(value, length) {}
  String(const uint8_t* value, size_t length)
      : value_(reinterpret_cast<const char*>(value), length) {}
  String(const std::string& value) : value_(value) {}
  template<class T, typename std::enable_if<std::is_integral<T>::value, int>::type = 0>
  String(T value) : value_(std::to_string(value)) {}
  template<class T, typename std::enable_if<std::is_integral<T>::value, int>::type = 0>
  String(T value, unsigned) : value_(std::to_string(value)) {}
  template<class T, typename std::enable_if<std::is_floating_point<T>::value, int>::type = 0>
  String(T value, unsigned decimals = 2) {
    std::ostringstream stream;
    stream << std::fixed << std::setprecision(decimals) << value;
    value_ = stream.str();
  }
  size_t length() const { return value_.size(); }
  const char* c_str() const { return value_.c_str(); }
  char operator[](size_t index) const { return value_[index]; }
  String substring(size_t first, size_t last = std::string::npos) const {
    return value_.substr(first, last == std::string::npos ? last : last - first);
  }
  String& operator+=(const String& other) { value_ += other.value_; return *this; }
  friend String operator+(const String& a, const String& b) { return a.value_ + b.value_; }
  friend bool operator<(const String& a, const String& b) { return a.value_ < b.value_; }
};
