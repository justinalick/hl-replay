// C++17 HGB1 consumer. Read a connected stream on stdin. EOF is a gap.
#include <cstdint>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>

struct Level { std::int64_t price; std::uint64_t lots; std::uint32_t count; };
struct Fill { std::uint64_t oid; bool ask; std::int64_t price; std::uint64_t lots; };
struct Block {
    std::uint64_t revision, height, ts_ns, verified;
    std::uint32_t px_decimals, sz_decimals;
    std::string symbol;
    std::vector<Level> bids, asks;
    std::vector<Fill> fills;
};

void require(bool ok) {
    if (!ok) throw std::runtime_error("feed gap or invalid HGB1 frame");
}

struct Cursor {
    const unsigned char *p;
    std::uint64_t take(unsigned n) {
        std::uint64_t value = 0;
        for (unsigned i = 0; i < n; ++i) value |= std::uint64_t(*p++) << (8*i);
        return value;
    }
    std::uint32_t u32() { return static_cast<std::uint32_t>(take(4)); }
    std::int64_t price() {
        const auto bits = take(8);
        if (bits <= INT64_MAX) return static_cast<std::int64_t>(bits);
        return -1 - static_cast<std::int64_t>(~bits);
    }
};

void read_exact(unsigned char *p, std::size_t n) {
    require(bool(std::cin.read(reinterpret_cast<char*>(p), n)));
}

// Reject truncated, overlong, surrogate and out-of-range UTF-8 sequences.
void check_symbol(const std::string &name) {
    std::size_t i = 0;
    auto next = [&] {
        require(i < name.size());
        return static_cast<unsigned char>(name[i++]);
    };
    while (i < name.size()) {
        const auto lead = next();
        if (lead < 0x80) continue;
        require(lead >= 0xc2 && lead <= 0xf4);
        const int count = lead < 0xe0 ? 1 : lead < 0xf0 ? 2 : 3;
        for (int j = 0; j < count; ++j) {
            const auto byte = next();
            require(byte >= 0x80 && byte <= 0xbf);
            if (j == 0) {
                if (lead == 0xe0) require(byte >= 0xa0);
                if (lead == 0xed) require(byte < 0xa0);
                if (lead == 0xf0) require(byte >= 0x90);
                if (lead == 0xf4) require(byte < 0x90);
            }
        }
    }
}

// Validate all lengths before walking variable-length records.
void read_block(Block &b, std::vector<unsigned char> &buf) {
    unsigned char length[4];
    read_exact(length, 4);
    const auto n = Cursor{length}.u32();
    require(n >= 52 && n <= (1u<<20));
    buf.resize(n);
    read_exact(buf.data(), n);
    Cursor in{buf.data()};
    require(in.u32() == 0x31424748);
    b.revision = in.take(8);
    b.height = in.take(8);
    b.ts_ns = in.take(8);
    b.verified = in.take(8);
    b.px_decimals = in.u32();
    b.sz_decimals = in.u32();
    const auto name = in.take(1), bids = in.take(1), asks = in.take(1);
    require(b.revision && name && bids <= 20 && asks <= 20 && in.take(1) == 0);
    const auto fills = in.take(4);
    require(52 + name + 20*(bids+asks) + 25*fills == n);
    b.symbol.assign(reinterpret_cast<const char*>(in.p), name);
    require(b.verified <= b.height);
    check_symbol(b.symbol);
    in.p += name;
    b.bids.resize(bids);
    b.asks.resize(asks);
    for (auto side : {&b.bids, &b.asks}) {
        const bool bid = side == &b.bids;
        for (std::size_t i = 0; i < side->size(); ++i) {
            auto &level = (*side)[i];
            level = {in.price(), in.take(8), in.u32()};
            require(level.count > 0);
            if (i) {
                const auto previous = (*side)[i-1].price;
                require(bid ? previous > level.price : previous < level.price);
            }
        }
    }
    b.fills.resize(fills);
    for (auto &f : b.fills) {
        const auto oid = in.take(8), ask = in.take(1);
        require(ask <= 1);
        f = {oid, ask == 1, in.price(), in.take(8)};
        require(f.lots > 0);
    }
}

int main() try {
    std::vector<unsigned char> buf;
    Block b{}, last{};
    for (;;) {
        read_block(b, buf);
        if (last.revision)
            require(last.height != UINT64_MAX && last.height+1 == b.height &&
                    last.ts_ns <= b.ts_ns && last.verified <= b.verified &&
                    last.symbol == b.symbol && last.revision == b.revision &&
                    last.px_decimals == b.px_decimals && last.sz_decimals == b.sz_decimals);
        // Consume only here. Check symbol, revision and freshness against desk policy.
        std::cout << b.symbol << ' ' << b.height << ' ' << b.bids.size()
                  << ' ' << b.asks.size() << ' ' << b.fills.size() << '\n';
        std::swap(last, b);
    }
} catch (const std::exception &e) {
    std::cerr << e.what() << '\n';
    return 1;
}
