/* A real PipeWire video consumer for isolated regression tests, not a runtime service. */
#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <spa/param/buffers.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/ioctl.h>
#include <linux/dma-buf.h>

struct trial {
    struct pw_main_loop *loop;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_video_info_raw format;
    uint32_t target;
    unsigned frames, changed, goal, format_changes, dmabuf_frames;
    bool expect_stop, stopped, use_dmabuf;
    uint64_t last_hash;
};
static void process(void *data) {
    struct trial *t = data;
    struct pw_buffer *b = pw_stream_dequeue_buffer(t->stream);
    if (!b) return;
    struct spa_buffer *buffer = b->buffer;
    if (buffer->n_datas && buffer->datas[0].chunk) {
        struct spa_data *d = &buffer->datas[0];
        unsigned char *mapping = MAP_FAILED;
        size_t length = 0;
        const unsigned char *bytes = NULL;
        uint32_t size = 0;
        struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ};
        if (d->type == SPA_DATA_DmaBuf && d->fd >= 0 && d->chunk->stride > 0) {
            /* This test requests linear buffers only. CPU readback checks actual GPU writes. */
            length = (size_t) d->chunk->stride * t->format.size.height + d->chunk->offset;
            if (length > 0 && length < 268435456 && ioctl(d->fd, DMA_BUF_IOCTL_SYNC, &sync) == 0) {
                mapping = mmap(NULL, length, PROT_READ, MAP_SHARED, d->fd, 0);
                if (mapping != MAP_FAILED) {
                    bytes = mapping + d->chunk->offset;
                    size = length - d->chunk->offset;
                    t->dmabuf_frames++;
                }
            }
        } else if (d->data) {
            size = SPA_MIN(d->chunk->size, d->maxsize - SPA_MIN(d->chunk->offset, d->maxsize));
            bytes = (const unsigned char *) d->data + d->chunk->offset;
        }
        uint64_t hash = 1469598103934665603ULL;
        for (uint32_t i = 0; i < size; i += 101) hash = (hash ^ bytes[i]) * 1099511628211ULL;
        if (size && t->format.size.width && t->format.size.height) {
            t->frames++;
            t->changed += t->frames > 1 && hash != t->last_hash;
            t->last_hash = hash;
        }
        if (mapping != MAP_FAILED) {
            munmap(mapping, length);
            sync.flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ;
            ioctl(d->fd, DMA_BUF_IOCTL_SYNC, &sync);
        }
    }
    pw_stream_queue_buffer(t->stream, b);
    if (!t->expect_stop && t->frames >= t->goal) pw_main_loop_quit(t->loop);
}
static void format_changed(void *data, uint32_t id, const struct spa_pod *param) {
    struct trial *t = data;
    if (id != SPA_PARAM_Format || !param) return;
    struct spa_video_info_raw next = {0};
    if (spa_format_video_raw_parse(param, &next) < 0) return;
    if (t->format.size.width && (next.size.width != t->format.size.width || next.size.height != t->format.size.height)) t->format_changes++;
    t->format = next;
    unsigned char buffer[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buffer, sizeof(buffer));
    const struct spa_pod *params[] = { spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_buffers, SPA_POD_CHOICE_RANGE_Int(8, 2, 16),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(t->use_dmabuf ? (1 << SPA_DATA_DmaBuf) : (1 << SPA_DATA_MemFd) | (1 << SPA_DATA_MemPtr))) };
    pw_stream_update_params(t->stream, params, 1);
}
static void state_changed(void *data, enum pw_stream_state old, enum pw_stream_state state, const char *error) {
    (void) old;
    struct trial *t = data;
    fprintf(stderr, "consumer state %s %s\n", pw_stream_state_as_string(state), error ? error : "");
    if (state == PW_STREAM_STATE_ERROR) pw_main_loop_quit(t->loop);
    if (t->expect_stop && t->frames > 0 && (state == PW_STREAM_STATE_PAUSED || state == PW_STREAM_STATE_UNCONNECTED)) {
        t->stopped = true;
        pw_main_loop_quit(t->loop);
    }
}
static const struct pw_stream_events events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = state_changed,
    .param_changed = format_changed,
    .process = process,
};
int main(int argc, char **argv) {
    if (argc != 3) return 2;
    pw_init(&argc, &argv);
    struct trial t = {0};
    t.target = (uint32_t) strtoul(argv[2], NULL, 10);
    t.goal = getenv("LINGXI_TEST_FRAMES") ? (unsigned) atoi(getenv("LINGXI_TEST_FRAMES")) : 10;
    t.expect_stop = getenv("LINGXI_TEST_EXPECT_STOP") != NULL;
    t.use_dmabuf = getenv("LINGXI_TEST_DMABUF") != NULL;
    t.loop = pw_main_loop_new(NULL);
    struct pw_context *context = pw_context_new(pw_main_loop_get_loop(t.loop), NULL, 0);
    t.core = pw_context_connect_fd(context, atoi(argv[1]), NULL, 0);
    if (!t.core) return 3;
    char target[32];
    snprintf(target, sizeof(target), "%u", t.target);
    t.stream = pw_stream_new(t.core, "Lingxi capture regression consumer", pw_properties_new(PW_KEY_MEDIA_TYPE, "Video", PW_KEY_MEDIA_CATEGORY, "Capture", PW_KEY_MEDIA_ROLE, "Screen", PW_KEY_TARGET_OBJECT, target, NULL));
    struct spa_hook listener;
    pw_stream_add_listener(t.stream, &listener, &events, &t);
    unsigned char buffer[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buffer, sizeof(buffer));
    struct spa_pod_frame format_frame;
    spa_pod_builder_push_object(&b, &format_frame, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
    spa_pod_builder_add(&b,
        SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
        SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(4, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_RGBA), 0);
    if (t.use_dmabuf) spa_pod_builder_add(&b, SPA_FORMAT_VIDEO_modifier, SPA_POD_Long(0), 0);
    const struct spa_pod *params[] = {spa_pod_builder_pop(&b, &format_frame)};
    pw_stream_connect(t.stream, PW_DIRECTION_INPUT, PW_ID_ANY, PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_AUTOCONNECT, params, 1);
    pw_main_loop_run(t.loop);
    printf("{\"frames\":%u,\"changed\":%u,\"width\":%u,\"height\":%u,\"format_changes\":%u,\"dmabuf_frames\":%u,\"stopped\":%s}\n", t.frames, t.changed, t.format.size.width, t.format.size.height, t.format_changes, t.dmabuf_frames, t.stopped ? "true" : "false");
    pw_stream_destroy(t.stream);
    pw_core_disconnect(t.core);
    pw_context_destroy(context);
    pw_main_loop_destroy(t.loop);
    return (t.expect_stop ? t.stopped && t.frames > 0 : t.frames >= t.goal && t.changed > 0) ? 0 : 1;
}
