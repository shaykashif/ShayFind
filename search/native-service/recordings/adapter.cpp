// CTranslate2 exposes a C++ API. Keep all C++ objects, futures and exceptions
// on this side of the boundary. Input and output buffers belong to Rust.
#include <ctranslate2/models/whisper.h>
#include <algorithm>
#include <cstdio>

using namespace ctranslate2;
using namespace ctranslate2::models;

struct Decoder {
    std::vector<std::shared_ptr<const Model>> replicas;
    Whisper whisper;

    static auto load(const char* directory) {
        ModelLoader loader{std::string(directory)};
        loader.compute_type = ComputeType::INT8;
        return loader.load();
    }

    explicit Decoder(const char* directory)
        : replicas(load(directory)), whisper(replicas, ReplicaPoolConfig{4}) {}
};

#ifdef _WIN32
#define API extern "C" __declspec(dllexport)
#else
#define API extern "C" __attribute__((visibility("default")))
#endif
API Decoder* sf_create(const char* directory) noexcept {
    try {
        return new Decoder(directory);
    } catch (...) {
        return nullptr;
    }
}

API void sf_destroy(Decoder* decoder) noexcept {
    delete decoder;
}

// Capacity is 448 generated IDs, 449 alignment boundaries, one language ID.
// Clock ticks represent 20 ms. The token stream includes segment markers.
API int sf_run(Decoder* decoder, float* mel, size_t frames, unsigned* ids,
               unsigned* times, unsigned* language) noexcept {
    try {
        if (frames == 0 || frames > 3000) return -1;
        auto& model = decoder->whisper;
        const auto& vocab = static_cast<const WhisperModel&>(*decoder->replicas.at(0)).get_vocabulary();
        StorageView input({1, 80, 3000}, mel, Device::CPU);
        auto encoded = model.encode(input, false).get();
        if (!*language) {
            auto detected = model.detect_language(encoded).at(0).get();
            *language = static_cast<unsigned>(vocab.to_id(detected.at(0).first, false));
        }
        std::vector<size_t> prompt{vocab.to_id("<|startoftranscript|>", false),
                                   *language, vocab.to_id("<|transcribe|>", false)};
        WhisperOptions options;
        options.beam_size = 3;
        options.return_no_speech_prob = true;
        options.return_scores = true;
        auto result = model.generate(encoded, std::vector<std::vector<size_t>>{prompt}, options).at(0).get();
        auto& tokens = result.sequences_ids.at(0);
        if (tokens.size() > 448) return -2;
        const float logprob = result.scores.at(0) * tokens.size() / (1 + tokens.size());
        if (result.no_speech_prob > 0.6f && logprob <= -1.f) return 0;

        std::vector<size_t> text;
        for (size_t i = 0; i < tokens.size(); ++i) {
            ids[i] = static_cast<unsigned>(tokens[i]);
            if (tokens[i] < vocab.eos_id()) text.push_back(tokens[i]);
        }
        if (text.empty()) return 0;
        auto alignment = model.align(encoded, prompt, {text}, {frames}, 7).at(0).get();
        size_t next = 0;
        for (auto [token, time] : alignment.alignments) {
            if (token == static_cast<dim_t>(next) && next <= text.size()) {
                times[next++] = static_cast<unsigned>(time);
            }
        }
        if (next != text.size() + 1) return -3;
        return static_cast<int>(tokens.size());
    } catch (...) {
        return -4;
    }
}
