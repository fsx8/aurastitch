#ifndef AURASTITCH_H
#define AURASTITCH_H

// AuraStitch C ABI (minimal).
//
// Stability / versioning:
// - This header describes ABI major version 1.
// - Within a major version, functions and struct layouts are backward compatible.
// - Breaking changes require incrementing the ABI major.
//
// Ownership rules:
// - `as_project_t*` is an owned handle. Release it with `as_project_free`.
//   Using a handle after `as_project_free` (including calling `as_project_free`
//   twice on the same handle) is detected and reported as an
//   AS_STATUS_INVALID_ARGUMENT error instead of being undefined behavior.
//   A use after free is DETECTED, not synchronised: do not call
//   `as_project_free` concurrently with `as_align`/`as_render` on the same
//   handle — treat the handle as owned by one operation at a time. (The
//   implementation keeps an in-flight operation's payload alive via an Arc,
//   so such a race fails cleanly instead of corrupting memory, but the
//   return value of the racing call is unspecified.)
// - `as_last_error_message` reports AS_STATUS_INVALID_ARGUMENT for a null
//   `out` WITHOUT overwriting the pending error message.
// - `as_string_t` returned by the API owns its bytes; release with `as_string_free`.
// - All API functions are thread-safe against each other on DISTINCT handles;
//   operations on the SAME handle must not run concurrently (see above).

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct as_project_t as_project_t;

typedef struct as_version_t {
  uint32_t major;
  uint32_t minor;
  uint32_t patch;
} as_version_t;

typedef enum as_status_t {
  AS_STATUS_OK = 0,
  AS_STATUS_INVALID_ARGUMENT = 1,
  AS_STATUS_IO = 2,
  AS_STATUS_JSON = 3,
  AS_STATUS_INTERNAL = 4,
  AS_STATUS_CANCELLED = 5
} as_status_t;

typedef struct as_string_t {
  char* ptr;
  size_t len;
} as_string_t;

// Returns the C ABI version implemented by this library.
as_version_t as_abi_version(void);

// Returns the last error message for the calling thread.
//
// Contract:
// - Clears-on-read: a successful call consumes the stored error; a subsequent
//   call returns an empty string.
// - A later failed API call overwrites the prior error message.
// - On success, writes an owned UTF-8 string into `out` (free with
//   `as_string_free`); when no error is stored, writes an empty string.
as_status_t as_last_error_message(as_string_t* out);

// Explicitly clear the last error state without consuming it.
// `as_last_error_message` already clears on a successful read; this is for
// hosts that want explicit control.
void as_error_clear(void);

// Free a string allocated by this ABI.
void as_string_free(as_string_t s);

// Open a project from JSON.
// `project_path` must be a UTF-8 path.
as_status_t as_project_open(const char* project_path, as_project_t** out_project);

// Create a project JSON from image paths and write it to `project_path`.
// `image_paths` is an array of UTF-8 paths.
as_status_t as_project_create_from_images(const char* project_path,
                                         const char* const* image_paths,
                                         size_t image_count,
                                         as_project_t** out_project);

void as_project_free(as_project_t* project);

// Align a project; returns a JSON string result.
as_status_t as_align(const as_project_t* project,
                     const char* cache_dir,
                     uint8_t shared_cache,
                     as_string_t* out_alignment_json);

// Render+export a project according to its output settings; returns a JSON report.
as_status_t as_render(const as_project_t* project,
                      const char* out_dir,
                      const char* cache_dir,
                      uint8_t shared_cache,
                      as_string_t* out_report_json);

// Export an output image from a tile store in `out_dir`.
// `format`: png|jpeg|tiff16
as_status_t as_export_from_tiles_rgb16(const char* out_dir,
                                       const char* output_path,
                                       const char* format,
                                       const char* project_json_path_or_null,
                                       as_string_t* out_sha256_hex);

#ifdef __cplusplus
}
#endif

#endif // AURASTITCH_H
