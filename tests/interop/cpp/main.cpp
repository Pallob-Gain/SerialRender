#include <SerialRender.h>
#include <SerialRenderBufferedChannel.h>
#include <esp_timer.h>
#include <algorithm>
#include <fstream>
#include <cstring>
#include <iostream>
#include <limits>
#include <stdexcept>
#include <string>
#include <vector>

static void require(bool condition, const char* message) {
  if (!condition) throw std::runtime_error(message);
}

static String receivedValue;
static bool receivedCommand = false;
static void onValue(String value) { receivedValue = value; }
static void onCommand() { receivedCommand = true; }

class MemoryStream : public Stream {
 public:
  std::vector<uint8_t> received;
  std::vector<uint8_t> written;
  size_t cursor = 0;

  int available() override { return static_cast<int>(received.size() - cursor); }
  int read() override {
    return available() == 0 ? -1 : received[cursor++];
  }
  size_t write(const uint8_t* bytes, size_t length) override {
    // Force partial writes, exercising the wrapper's complete-write handling.
    const size_t count = std::min<size_t>(length, 3);
    written.insert(written.end(), bytes, bytes + count);
    return count;
  }
  void command(SerialRender& device, const char* text) {
    const std::string command = std::string(text) + "\r\n";
    received.insert(received.end(), command.begin(), command.end());
    while (available() > 0) device.poll(1);
  }
};

int main(int argc, char** argv) {
  try {
    require(argc == 2, "usage: cpp-interop <output.bin>");
    MemoryStream stream;
    SerialRender device;
    require(device.addChannel(0x1234, "V", "V"), "add channel failed");
    require(device.addChannel(0x1235, "I", "A"), "second channel failed");
    require(!device.addChannel(0x1234, "duplicate", "V"), "duplicate ID accepted");
    require(!device.addChannel(2, "\xff", "V"), "invalid UTF-8 accepted");
    require(device.begin(stream, "S3!", 0x12345678), "begin failed");
    require(device.streaming(), "device must stream without a host start command");
    require(device.channelEnabled(0x1234) && device.channelEnabled(0x1235),
            "channels must initially be enabled");
    require(!device.channelEnabled(99), "unknown channel enabled");
    device.poll(); // Initial announcements do not depend on a host being present.

    stream.command(device, "SRH");
    require(device.streaming(), "discovery stopped streaming");

    const float values[] = {1.0f, -2.5f};
    require(!device.samples(0x1234, 1000, 0, values, 2), "zero interval accepted");
    require(!device.samples(0x1234, UINT64_MAX, 10, values, 2), "timestamp overflow accepted");
    require(!device.samples(0x1234, 1000, 10, values, 0), "empty sample batch accepted");
    require(!device.sample(0x1234, 1000, std::numeric_limits<float>::infinity()),
            "nonfinite sample accepted");
    require(device.samples(0x1234, 1000, 10, values, 2), "sample batch failed");
    float large[256];
    for (size_t i = 0; i < 256; ++i) large[i] = static_cast<float>(i) / 4.0f;
    require(device.samples(0x1234, 2000, 10, large, 256), "maximum batch failed");

    stream.command(device, "SRD=4660");
    require(!device.channelEnabled(0x1234) && device.channelEnabled(0x1235),
            "individual disable affected wrong channel");
    const size_t disabledBefore = stream.written.size();
    require(!device.sample(0x1234, 5000, 3.0f), "disabled channel accepted data");
    require(stream.written.size() == disabledBefore, "disabled channel emitted bytes");
    require(device.sample(0x1235, 5000, 2.0f), "other channel stopped sending");
    const size_t invalidBefore = stream.written.size();
    for (const char* invalid : {"SRE=unknown", "SRE=65536", "SRE=-1", "SRE=4660x", "SRE=99"})
      stream.command(device, invalid);
    require(!device.channelEnabled(0x1234), "invalid subscription changed state");
    require(stream.written.size() == invalidBefore, "invalid subscription acknowledged");
    stream.command(device, "SRE=4660");
    require(device.channelEnabled(0x1234), "individual enable failed");
    require(device.sample(0x1234, 6000, 3.0f), "re-enabled sample failed");
    stream.command(device, "SRD=*");
    require(!device.channelEnabled(0x1234) && !device.channelEnabled(0x1235),
            "disable all failed");
    stream.command(device, "SRE=*");
    require(device.channelEnabled(0x1234) && device.channelEnabled(0x1235),
            "enable all failed");
    require(device.onCommand("FRQ", onValue), "custom value registration failed");
    require(device.onCommand("TST", onCommand), "custom command registration failed");
    require(!device.onCommand("SRE", onValue), "reserved subscription handler replaced");
    require(!device.onCommand("BADNAME", onValue), "invalid command name accepted");
    stream.command(device, "FRQ=2");
    stream.command(device, "TST");
    require(std::string(receivedValue.c_str()) == "2" && receivedCommand,
            "custom command callbacks failed");
    require(device.sendConsole("custom command received"), "framed console response failed");

    stream.command(device, "SRP");
    require(!device.streaming(), "pause command failed");
    const size_t before = stream.written.size();
    require(!device.sample(0x1234, 9000, 0.0f), "paused sample accepted");
    require(stream.written.size() == before, "paused sample emitted bytes");
    stream.command(device, "SRH");
    require(!device.streaming(), "rediscovery unpaused device");
    stream.command(device, "SRS");
    require(device.sample(0x1234, 10000, -3.0f), "resumed sample failed");
    require(device.transmissionFailures() == 0, "unexpected write failure");
    stream.command(device, "SRD=4660");

    // Restart the same wrapper object, preserving its declared channels while
    // beginning a new device session. Its first new batch must start at zero.
    device.end();
    require(!device.streaming(), "end left device streaming");
    const size_t restartedOffset = stream.written.size();
    require(device.begin(stream, "S3 restarted", 0x87654321), "second begin failed");
    require(device.streaming() && device.channelEnabled(0x1234),
            "new session did not reset streaming and subscriptions");
    device.poll();
    require(device.sample(0x1234, 0x100000064ULL, 4.0f), "new-session sample failed");

    // Modern host negotiation, lossless compressed fixture, maximum compressed
    // and raw blocks, and incompressible fallback.
    stream.command(device, "SRC=1");
    require(device.compressionEnabled(), "compression negotiation failed");
    require(!device.onCommand("SRC", onValue), "reserved codec handler replaced");
    for (const char* invalid : {"SRC=2", "SRC=-1", "SRC=01", "SRC="})
      stream.command(device, invalid);
    require(device.compressionEnabled(), "invalid codec request changed state");
    float fixture[4];
    const uint32_t fixtureBits[] = {0x3f800000, 0x3f800001, 0x3f800003, 0x3f800000};
    std::memcpy(fixture, fixtureBits, sizeof(fixture));
    require(device.samples(0x1234, 5000000000ULL, 10, fixture, 4), "compressed fixture failed");
    require(device.transferStats().compressedBatches == 1, "threshold fixture was not compressed");
    float dense[1024];
    for (float& value : dense) value = -0.0f;
    require(device.samples(0x1234, 6000000000ULL, 10, dense, 1024), "maximum compressed batch failed");
    float noise[128];
    uint32_t random = 0x12345678;
    for (float& value : noise) {
      random ^= random << 13; random ^= random >> 17; random ^= random << 5;
      const uint32_t bits = (random & 0x807fffffU) | ((random % 254 + 1) << 23);
      std::memcpy(&value, &bits, sizeof(bits));
    }
    const uint64_t compressedBefore = device.transferStats().compressedBatches;
    require(device.samples(0x1234, 7000000000ULL, 10, noise, 128), "noise batch failed");
    require(device.transferStats().compressedBatches == compressedBefore, "incompressible data expanded");
    const uint64_t attempts = device.transferStats().compressionAttempts;
    require(device.samples(0x1234, 7100000000ULL, 10, noise, 128), "backoff noise batch failed");
    require(device.transferStats().compressionAttempts == attempts, "noise retried before cooldown");
    // Changing mode explicitly restarts codec probing, even inside the cooldown.
    stream.command(device, "SRC=1");
    require(device.samples(0x1234, 7200000000ULL, 10, noise, 128), "mode-reset noise batch failed");
    require(device.transferStats().compressionAttempts == attempts + 1, "SRC did not reset codec cooldown");
    require(device.samples(0x1234, 7300000000ULL, 10, dense, 1024), "cooldown flat batch failed");
    require(device.transferStats().compressionAttempts == attempts + 1, "flat signal bypassed cooldown");
    serialrenderTestMicros += 100000;
    require(device.samples(0x1234, 7400000000ULL, 10, dense, 1024), "retry flat batch failed");
    require(device.transferStats().compressionAttempts == attempts + 2 &&
            device.transferStats().compressedBatches == compressedBefore + 1,
            "codec did not resume after cooldown");
    stream.command(device, "SRC=0");
    for (size_t i = 0; i < 1024; ++i) dense[i] = static_cast<float>(i) / 4.0f;
    require(device.samples(0x1234, 8000000000ULL, 10, dense, 1024), "maximum raw batch failed");
    stream.command(device, "SRH");
    require(!device.compressionEnabled(), "discovery did not restore legacy transfer");
    const uint64_t legacyBefore = device.transferStats().sampleBatches;
    require(device.samples(0x1234, 9000000000ULL, UINT32_MAX, dense, 1024), "legacy split failed");
    require(device.transferStats().sampleBatches == legacyBefore + 4, "legacy maximum was not split");

    // Fixed-capacity, latency-bounded accumulation preserves real irregular times.
    SerialRenderBufferedChannel<4> buffered(device, 0x1235, 1000);
    constexpr uint64_t base = 10000000000000ULL;
    for (size_t i = 0; i < 4; ++i)
      require(buffered.push(base + i * 10, static_cast<float>(i)), "buffer capacity flush failed");
    require(buffered.pending() == 0, "full buffer was not flushed");
    require(buffered.push(base + 100, 4.0f) && buffered.push(base + 110, 5.0f), "buffer push failed");
    require(!buffered.push(base + 110, 7.0f), "nonincreasing buffered timestamp accepted");
    require(buffered.push(base + 125, 6.0f), "irregular timestamp split failed");
    require(buffered.pending() == 1, "irregular interval was invented");
    require(buffered.flushIfDue(base + 1124) && buffered.pending() == 1, "buffer flushed before deadline");
    require(buffered.flushIfDue(base + 1125) && buffered.pending() == 0, "buffer latency flush failed");
    require(buffered.push(base + 2000, 9.0f), "pending disable test failed");
    stream.command(device, "SRD=4661");
    stream.command(device, "SRE=4661");
    require(buffered.push(base + 3000, 1.0f), "re-enabled buffer push failed");
    require(buffered.pending() == 1, "old values survived a disable/enable cycle");
    require(buffered.flushIfDue(base + 4000), "final buffer flush failed");
    require(device.transferStats().wireBytes == stream.written.size() - restartedOffset, "wire accounting mismatch");

    std::ofstream output(argv[1], std::ios::binary);
    require(static_cast<bool>(output), "cannot open output fixture");
    output.write(reinterpret_cast<const char*>(stream.written.data()),
                 static_cast<std::streamsize>(stream.written.size()));
    output.close();
    require(static_cast<bool>(output), "cannot write output fixture");
    // A wildcard also applies to channels registered after the command. These
    // independent assertions keep the main cross-language fixture readable.
    device.end();
    MemoryStream dynamicStream;
    SerialRender dynamicDevice;
    require(dynamicDevice.addChannel(0, "first"), "dynamic first channel failed");
    require(dynamicDevice.begin(dynamicStream, "dynamic", 1), "dynamic begin failed");
    dynamicDevice.poll();
    dynamicStream.command(dynamicDevice, "SRD=*");
    require(dynamicDevice.addChannel(1, "second"), "dynamic second channel failed");
    require(!dynamicDevice.channelEnabled(1), "new channel ignored disable-all default");
    dynamicStream.command(dynamicDevice, "SRE=*");
    require(dynamicDevice.addChannel(2, "third"), "dynamic third channel failed");
    require(dynamicDevice.channelEnabled(2), "new channel ignored enable-all default");
    std::cout << "C++ wrapper emitted " << stream.written.size()
              << " bytes using the real upstream Packet Device implementation.\n";
    return 0;
  } catch (const std::exception& error) {
    std::cerr << error.what() << '\n';
    return 1;
  }
}
