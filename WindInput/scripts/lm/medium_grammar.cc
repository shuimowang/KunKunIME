// Select an offline pinyin grammar from Wanxiang LTS. All saved values are
// copied from the full model. See desktop-grammar.md for input hashes
// and build commands. Build with C++17 and darts-clone's darts.h.
#include "darts.h"
#include <algorithm>
#include <array>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <string>
#include <unordered_map>
#include <vector>

namespace {
using Key = std::string;  // Bytes in Rime's compact codepoint encoding.
using Entries = std::unordered_map<Key, int>;

class Grammar {
public:
    explicit Grammar(const char* path) {
        std::ifstream in(path, std::ios::binary);
        std::array<char, 32> format{};
        std::array<uint32_t, 3> meta{};
        in.read(format.data(), format.size());
        in.read(reinterpret_cast<char*>(meta.data()), sizeof(meta));
        if (!in || std::memcmp(format.data(), "Rime::Grammar/1.0", 17) ||
            !meta[1] || meta[2] < 4)
            throw std::runtime_error(std::string("invalid grammar header: ") + path);
        in.seekg(40ULL + meta[2]);
        units_.resize(meta[1]);
        in.read(reinterpret_cast<char*>(units_.data()), units_.size() * sizeof(uint32_t));
        if (!in) throw std::runtime_error(std::string("incomplete grammar: ") + path);
    }
    size_t missing() const { return units_.size(); }
    size_t find(const Key& key) const {
        size_t node = 0;
        for (unsigned char c : key) {
            node = base(node) ^ c;
            if (!labeled(node, c)) return missing();
        }
        return node;
    }
    int value(size_t node) const {
        if (node == missing() || !(units_[node] & 0x100)) return -1;
        return static_cast<int>(units_.at(base(node)) & 0x7fffffff);
    }
    int lookup(const Key& key) const { return value(find(key)); }
    template<class F> void visit(size_t node, Key& key, F& callback) const {
        if (value(node) >= 0) callback(key);
        const size_t parent = base(node);
        for (unsigned c = 1; c < 256; ++c) {
            const size_t child = parent ^ c;
            if (!labeled(child, c)) continue;
            key.push_back(static_cast<char>(c));
            visit(child, key, callback);
            key.pop_back();
        }
    }
private:
    std::vector<uint32_t> units_;
    size_t base(size_t node) const {
        const auto unit = units_[node];
        return node ^ ((unit >> 10) << ((unit & 0x200) >> 6));
    }
    bool labeled(size_t node, unsigned c) const {
        return node < units_.size() && (units_[node] & 0x800000ff) == c;
    }
};

void select_seed(const Grammar& seed, const Grammar& full, Entries& kept) {
    auto retain = [&](const Key& key) {
        const int value = full.lookup(key);
        if (value >= 0) kept.emplace(key, value);
    };
    Key key;
    seed.visit(0, key, retain);
}

void observe(const std::vector<uint16_t>& clause, const Grammar& full, Entries& kept) {
    for (size_t start = 0; start < clause.size(); ++start) {
        Key key;
        for (size_t end = start; end < std::min(start + 6, clause.size()); ++end) {
            const unsigned high = (clause[end] >> 8) + 0x40, low = clause[end] & 255;
            key.push_back(static_cast<char>(low ? high : 0xe1));
            key.push_back(static_cast<char>(low ? low : high));
            size_t node = full.find(key);
            if (node == full.missing()) break;
            int value = full.value(node);
            if (value >= 0 && end > start) kept.emplace(key, value);
            if (end + 1 == clause.size() && end - start < 3) {
                int terminal = full.lookup(key + '$');
                if (terminal >= 0) kept.emplace(key + '$', terminal);
            }
        }
    }
}
void add_corpus(const char* path, const Grammar& full, Entries& kept) {
    std::ifstream in(path);
    if (!in) throw std::runtime_error(std::string("cannot read corpus: ") + path);
    Key line;
    std::vector<uint16_t> clause;
    while (std::getline(in, line)) {
        for (size_t i = 0; i < line.size();) {
            // Basic Han U+4E00..U+9FFF always has a three-byte UTF-8 encoding.
            const unsigned lead = static_cast<unsigned char>(line[i++]);
            if ((lead & 0xf0) == 0xe0 && i + 1 < line.size()) {
                const unsigned b = static_cast<unsigned char>(line[i]), c = static_cast<unsigned char>(line[i + 1]);
                const unsigned cp = ((lead & 15) << 12) | ((b & 63) << 6) | (c & 63);
                if ((b >> 6) == 2 && (c >> 6) == 2 && cp >= 0x4e00 && cp <= 0x9fff) {
                    clause.push_back(static_cast<uint16_t>(cp));
                    i += 2;
                    continue;
                }
            }
            if (!clause.empty()) { observe(clause, full, kept); clause.clear(); }
        }
        observe(clause, full, kept);
        clause.clear();
    }
    if (in.bad()) throw std::runtime_error(std::string("corpus read failed: ") + path);
}

void pack(const Entries& kept, const char* path) {
    using Item = Entries::value_type;
    std::vector<const Item*> terms;
    terms.reserve(kept.size());
    for (const auto& item : kept) terms.push_back(&item);
    std::sort(terms.begin(), terms.end(), [](const Item* a, const Item* b) { return a->first < b->first; });
    std::vector<const char*> keys;
    std::vector<size_t> lengths;
    std::vector<int> values;
    for (const Item* item : terms) {
        keys.push_back(item->first.data());
        lengths.push_back(item->first.size());
        values.push_back(item->second);
    }
    Darts::DoubleArray array;
    if (array.build(keys.size(), keys.data(), lengths.data(), values.data()))
        throw std::runtime_error("could not build Darts array");
    std::ofstream out(path, std::ios::binary);
    const char format[32] = "Rime::Grammar/1.0";
    uint32_t header[] = {0, static_cast<uint32_t>(array.size()), 4};
    out.write(format, sizeof format);
    out.write(reinterpret_cast<const char*>(header), sizeof header);
    out.write(reinterpret_cast<const char*>(array.array()), array.total_size());
    out.close();
    if (!out) throw std::runtime_error(std::string("could not write output: ") + path);
}
} // namespace

int main(int argc, char** argv) {
    if (argc < 5) {
        std::cerr << "usage: medium_grammar seed.gram full.gram out.gram corpus.txt [corpus.txt ...]\n";
        return 2;
    }
    try {
        Grammar seed(argv[1]), full(argv[2]);
        Entries kept;
        select_seed(seed, full, kept);
        std::cerr << "retained seed entries: " << kept.size() << '\n';
        for (int i = 4; i < argc; ++i) add_corpus(argv[i], full, kept);
        pack(kept, argv[3]);
        std::cerr << "packed " << kept.size() << " entries\n";
        return 0;
    } catch (const std::exception& e) {
        std::cerr << e.what() << '\n';
        return 1;
    }
}
