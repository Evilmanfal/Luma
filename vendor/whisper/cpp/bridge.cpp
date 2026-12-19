// What Luma calls: a few plain functions, so whisper.cpp's own structs (which
// change between versions) never cross into Rust.
#include "whisper.h"

extern "C" {

static void quiet(enum ggml_log_level, const char *, void *) {}

// The model, from its file's bytes. Null if it can't be used.
void * lw_open(const void * bytes, size_t len) {
    whisper_log_set(quiet, nullptr);
    whisper_context_params p = whisper_context_default_params();
    p.use_gpu = false;
    p.flash_attn = true;
    return whisper_init_from_buffer_with_params(const_cast<void *>(bytes), len, p);
}

void lw_close(void * ctx) { whisper_free((whisper_context *) ctx); }

// Words in 16 kHz mono sound. `lang`: "en"…, or "auto". 0 when it worked.
int lw_run(void * ctx, const float * pcm, int n, const char * lang, int threads, int audio_ctx, int most) {
    whisper_full_params p = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    p.n_threads = threads;
    p.language = lang;
    p.no_context = true;
    p.print_progress = p.print_realtime = p.print_special = p.print_timestamps = false;
    p.suppress_nst = true;
    p.audio_ctx = audio_ctx;
    // It can get stuck repeating itself: stop at what could have been said.
    p.max_tokens = most;
    // A segment for each word, with its times.
    p.token_timestamps = true;
    p.max_len = 1;
    p.split_on_word = true;
    p.greedy.best_of = 1;
    // No second tries at what it finds hard: they take longer, and make it
    // sure of words that were never said.
    p.temperature_inc = 0;
    return whisper_full((whisper_context *) ctx, p, pcm, n);
}

int lw_count(void * ctx) { return whisper_full_n_segments((whisper_context *) ctx); }
const char * lw_text(void * ctx, int i) { return whisper_full_get_segment_text((whisper_context *) ctx, i); }
// Times in hundredths of a second.
long long lw_start(void * ctx, int i) { return whisper_full_get_segment_t0((whisper_context *) ctx, i); }
long long lw_end(void * ctx, int i) { return whisper_full_get_segment_t1((whisper_context *) ctx, i); }
// How sure it is of a word (0 to 1).
float lw_sure(void * ctx, int i) {
    auto * c = (whisper_context *) ctx;
    float sum = 0; int n = 0;
    for (int k = 0; k < whisper_full_n_tokens(c, i); k++) {
        if (whisper_full_get_token_id(c, i, k) < whisper_token_eot(c)) { sum += whisper_full_get_token_p(c, i, k); n++; }
    }
    return n ? sum / n : 0;
}
const char * lw_lang(void * ctx) { return whisper_lang_str(whisper_full_lang_id((whisper_context *) ctx)); }

}
