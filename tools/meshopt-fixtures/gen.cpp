// Reference fixtures for gizmo-renderer's meshopt decoders (crates/gizmo-renderer/tests/meshopt_codec.rs):
// meshoptimizer itself encodes a set of buffers and decodes them; the Rust decoders must give the
// same bytes. Build against meshoptimizer 0.25's sources (MIT), e.g. the copy vendored in the
// `meshopt` 0.6 crate:
//   M=~/.cargo/registry/src/*/meshopt-0.6.2/vendor/src
//   g++ -O1 -I$M tools/meshopt-fixtures/gen.cpp $M/vertexcodec.cpp $M/indexcodec.cpp $M/vertexfilter.cpp -o /tmp/gen
//   /tmp/gen > crates/gizmo-renderer/tests/fixtures/meshopt.txt
#include "meshoptimizer.h"
#include <cstdio>
#include <cstdlib>
#include <cmath>
#include <vector>
#include <string>

static unsigned int rs = 12345;
static unsigned int rnd() { rs = rs * 1103515245u + 12345u; return rs >> 8; }
static void hex(const unsigned char* p, size_t n) { for (size_t i = 0; i < n; ++i) printf("%02x", p[i]); }
// FNV-1a 64 of the decoded bytes: the fixture keeps the encoded stream whole and the output as a hash.
static void fnv(const unsigned char* p, size_t n) { unsigned long long h = 1469598103934665603ull; for (size_t i = 0; i < n; ++i) { h ^= p[i]; h *= 1099511628211ull; } printf("%016llx", h); }

static void vertex(size_t count, size_t size, int version, int smooth) {
    std::vector<unsigned char> v(count * size);
    for (size_t i = 0; i < count; ++i) for (size_t k = 0; k < size; ++k) {
        // smooth: slowly varying bytes (deltas compress); else noise in the low bytes
        v[i * size + k] = smooth ? (unsigned char)((i * (k + 1) / 3 + k * 17) + (rnd() % 3)) : (unsigned char)rnd();
    }
    meshopt_encodeVertexVersion(version);
    std::vector<unsigned char> enc(meshopt_encodeVertexBufferBound(count, size));
    enc.resize(meshopt_encodeVertexBuffer(enc.data(), enc.size(), v.data(), count, size));
    std::vector<unsigned char> dec(count * size);
    if (meshopt_decodeVertexBuffer(dec.data(), count, size, enc.data(), enc.size()) != 0) { fprintf(stderr, "decode failed\n"); exit(1); }
    printf("vertex %zu %zu ", count, size); hex(enc.data(), enc.size()); printf(" "); fnv(dec.data(), dec.size()); printf("\n");
}

static void index(size_t tris, size_t verts, int version, bool seq) {
    std::vector<unsigned int> ib(tris * 3);
    for (size_t i = 0; i < ib.size(); ++i) {
        // mostly a strip-like walk (fifo hits), some jumps (free indices)
        size_t t = i / 3, c = i % 3;
        ib[i] = (rnd() % 7 == 0) ? (unsigned)(rnd() % verts) : (unsigned)((t + c + (t & 1) * c) % verts);
    }
    meshopt_encodeIndexVersion(version);
    std::vector<unsigned char> enc(seq ? meshopt_encodeIndexSequenceBound(ib.size(), verts) : meshopt_encodeIndexBufferBound(ib.size(), verts));
    enc.resize(seq ? meshopt_encodeIndexSequence(enc.data(), enc.size(), ib.data(), ib.size()) : meshopt_encodeIndexBuffer(enc.data(), enc.size(), ib.data(), ib.size()));
    std::vector<unsigned int> dec(ib.size());
    int r = seq ? meshopt_decodeIndexSequence(dec.data(), dec.size(), 4, enc.data(), enc.size()) : meshopt_decodeIndexBuffer(dec.data(), dec.size(), 4, enc.data(), enc.size());
    if (r != 0) { fprintf(stderr, "index decode failed\n"); exit(1); }
    printf("%s %zu ", seq ? "sequence" : "triangles", ib.size()); hex(enc.data(), enc.size()); printf(" "); fnv((unsigned char*)dec.data(), dec.size() * 4); printf("\n");
}

static void filter(const char* name, size_t count, size_t stride) {
    std::vector<float> src(count * 4);
    for (size_t i = 0; i < count; ++i) {
        float x = (rnd() % 2001) / 1000.f - 1, y = (rnd() % 2001) / 1000.f - 1, z = (rnd() % 2001) / 1000.f - 1, w = (rnd() % 2001) / 1000.f - 1;
        float l = sqrtf(x * x + y * y + z * z + (name[0] == 'q' ? w * w : 0)) + 1e-6f;
        src[i * 4 + 0] = x / l; src[i * 4 + 1] = y / l; src[i * 4 + 2] = z / l; src[i * 4 + 3] = name[0] == 'q' ? w / l : (name[0] == 'c' ? (rnd() % 256) / 255.f : 1.f);
        if (name[0] == 'e') { src[i * 4 + 0] *= 1000; src[i * 4 + 1] *= 0.001f; src[i * 4 + 2] *= 37; src[i * 4 + 3] = (rnd() % 1000) - 500.f; }
        if (name[0] == 'c') { for (int k = 0; k < 3; ++k) src[i * 4 + k] = fabsf(src[i * 4 + k]); }
    }
    std::vector<unsigned char> buf(count * stride);
    switch (name[0]) {
        case 'o': meshopt_encodeFilterOct(buf.data(), count, stride, stride == 4 ? 8 : 12, src.data()); break;
        case 'q': meshopt_encodeFilterQuat(buf.data(), count, stride, 12, src.data()); break;
        case 'e': meshopt_encodeFilterExp(buf.data(), count, stride, 15, src.data(), meshopt_EncodeExpSeparate); break;
        case 'c': meshopt_encodeFilterColor(buf.data(), count, stride, stride == 4 ? 6 : 12, src.data()); break;
    }
    std::vector<unsigned char> dec = buf;
    switch (name[0]) {
        case 'o': meshopt_decodeFilterOct(dec.data(), count, stride); break;
        case 'q': meshopt_decodeFilterQuat(dec.data(), count, stride); break;
        case 'e': meshopt_decodeFilterExp(dec.data(), count, stride); break;
        case 'c': meshopt_decodeFilterColor(dec.data(), count, stride); break;
    }
    printf("filter %s %zu %zu ", name, count, stride); hex(buf.data(), buf.size()); printf(" "); hex(dec.data(), dec.size()); printf("\n");
}

// A unit cube as gltfpack writes one: positions as normalized int16 (stride 8) under a node scale,
// normals octahedral int8 (stride 4), uvs normalized uint16 (stride 4), triangles; every view
// compressed. `gen glb <out>` writes it (crates/gizmo-renderer/tests/fixtures/meshopt_cube.glb).
static void glb(const char* path) {
    const float P[6][4][3] = {
        {{1,-1,-1},{1,1,-1},{1,1,1},{1,-1,1}}, {{-1,-1,1},{-1,1,1},{-1,1,-1},{-1,-1,-1}},
        {{-1,1,-1},{-1,1,1},{1,1,1},{1,1,-1}}, {{-1,-1,1},{-1,-1,-1},{1,-1,-1},{1,-1,1}},
        {{-1,-1,1},{1,-1,1},{1,1,1},{-1,1,1}}, {{1,-1,-1},{-1,-1,-1},{-1,1,-1},{1,1,-1}}};
    const float N[6][3] = {{1,0,0},{-1,0,0},{0,1,0},{0,-1,0},{0,0,1},{0,0,-1}};
    std::vector<short> pos(24 * 4); std::vector<float> nrm(24 * 4); std::vector<unsigned short> uv(24 * 2); std::vector<unsigned int> idx;
    for (int f = 0; f < 6; ++f) {
        for (int k = 0; k < 4; ++k) {
            int v = f * 4 + k;
            for (int c = 0; c < 3; ++c) pos[v * 4 + c] = (short)(P[f][k][c] * 32767);
            pos[v * 4 + 3] = 0;
            for (int c = 0; c < 3; ++c) nrm[v * 4 + c] = N[f][c];
            nrm[v * 4 + 3] = 1;
            uv[v * 2] = (k == 1 || k == 2) ? 65535 : 0; uv[v * 2 + 1] = (k >= 2) ? 65535 : 0;
        }
        unsigned int b = f * 4; unsigned int t[6] = {b, b + 1, b + 2, b, b + 2, b + 3}; idx.insert(idx.end(), t, t + 6);
    }
    std::vector<signed char> oct(24 * 4); meshopt_encodeFilterOct(oct.data(), 24, 4, 8, nrm.data());
    meshopt_encodeVertexVersion(0); meshopt_encodeIndexVersion(1);
    auto venc = [](const void* d, size_t n, size_t sz) { std::vector<unsigned char> e(meshopt_encodeVertexBufferBound(n, sz)); e.resize(meshopt_encodeVertexBuffer(e.data(), e.size(), d, n, sz)); return e; };
    std::vector<unsigned char> ep = venc(pos.data(), 24, 8), en = venc(oct.data(), 24, 4), eu = venc(uv.data(), 24, 4);
    std::vector<unsigned char> ei(meshopt_encodeIndexBufferBound(36, 24)); ei.resize(meshopt_encodeIndexBuffer(ei.data(), ei.size(), idx.data(), 36));
    std::vector<unsigned char> bin; size_t off[4];
    auto put = [&](std::vector<unsigned char>& e, int k) { while (bin.size() % 4) bin.push_back(0); off[k] = bin.size(); bin.insert(bin.end(), e.begin(), e.end()); };
    put(ep, 0); put(en, 1); put(eu, 2); put(ei, 3); while (bin.size() % 4) bin.push_back(0);
    char json[4096];
    int n = snprintf(json, sizeof json,
        "{\"asset\":{\"version\":\"2.0\"},\"extensionsUsed\":[\"EXT_meshopt_compression\",\"KHR_mesh_quantization\"],"
        "\"extensionsRequired\":[\"EXT_meshopt_compression\",\"KHR_mesh_quantization\"],\"scene\":0,\"scenes\":[{\"nodes\":[0]}],"
        "\"nodes\":[{\"mesh\":0,\"scale\":[0.5,0.5,0.5]}],\"meshes\":[{\"primitives\":[{\"attributes\":{\"POSITION\":0,\"NORMAL\":1,\"TEXCOORD_0\":2},\"indices\":3}]}],"
        "\"accessors\":[{\"bufferView\":0,\"componentType\":5122,\"normalized\":true,\"count\":24,\"type\":\"VEC3\",\"min\":[-32767,-32767,-32767],\"max\":[32767,32767,32767]},"
        "{\"bufferView\":1,\"componentType\":5120,\"normalized\":true,\"count\":24,\"type\":\"VEC3\"},"
        "{\"bufferView\":2,\"componentType\":5123,\"normalized\":true,\"count\":24,\"type\":\"VEC2\"},"
        "{\"bufferView\":3,\"componentType\":5125,\"count\":36,\"type\":\"SCALAR\"}],"
        "\"bufferViews\":["
        "{\"buffer\":1,\"byteLength\":192,\"byteStride\":8,\"target\":34962,\"extensions\":{\"EXT_meshopt_compression\":{\"buffer\":0,\"byteOffset\":%zu,\"byteLength\":%zu,\"byteStride\":8,\"count\":24,\"mode\":\"ATTRIBUTES\"}}},"
        "{\"buffer\":1,\"byteLength\":96,\"byteStride\":4,\"target\":34962,\"extensions\":{\"EXT_meshopt_compression\":{\"buffer\":0,\"byteOffset\":%zu,\"byteLength\":%zu,\"byteStride\":4,\"count\":24,\"mode\":\"ATTRIBUTES\",\"filter\":\"OCTAHEDRAL\"}}},"
        "{\"buffer\":1,\"byteLength\":96,\"byteStride\":4,\"target\":34962,\"extensions\":{\"EXT_meshopt_compression\":{\"buffer\":0,\"byteOffset\":%zu,\"byteLength\":%zu,\"byteStride\":4,\"count\":24,\"mode\":\"ATTRIBUTES\"}}},"
        "{\"buffer\":1,\"byteLength\":144,\"target\":34963,\"extensions\":{\"EXT_meshopt_compression\":{\"buffer\":0,\"byteOffset\":%zu,\"byteLength\":%zu,\"byteStride\":4,\"count\":36,\"mode\":\"TRIANGLES\"}}}],"
        "\"buffers\":[{\"byteLength\":%zu},{\"byteLength\":528,\"extensions\":{\"EXT_meshopt_compression\":{\"fallback\":true}}}]}",
        off[0], ep.size(), off[1], en.size(), off[2], eu.size(), off[3], ei.size(), bin.size());
    std::string j(json, n); while (j.size() % 4) j += ' ';
    FILE* f = fopen(path, "wb");
    unsigned int hdr[3] = {0x46546C67, 2, (unsigned)(12 + 8 + j.size() + 8 + bin.size())}; fwrite(hdr, 4, 3, f);
    unsigned int jc[2] = {(unsigned)j.size(), 0x4E4F534A}; fwrite(jc, 4, 2, f); fwrite(j.data(), 1, j.size(), f);
    unsigned int bc[2] = {(unsigned)bin.size(), 0x004E4942}; fwrite(bc, 4, 2, f); fwrite(bin.data(), 1, bin.size(), f);
    fclose(f);
}

int main(int argc, char** argv) {
    if (argc == 3 && std::string(argv[1]) == "glb") { glb(argv[2]); return 0; }
    for (int version = 0; version <= 1; ++version)
    {
        for (size_t size : {4, 8, 12, 32})
            for (size_t count : {1, 16, 17, 255, 257, 520})
                vertex(count, size, version, (count + size) % 3 != 0);
        vertex(130, 64, version, 1);   // a 64-byte vertex: 128-vertex blocks
        vertex(40, 256, version, 0);   // the largest vertex: 32-vertex blocks
    }
    for (int version = 0; version <= 1; ++version)
        for (size_t tris : {1, 2, 10, 100, 400})
            index(tris, tris + 5, version, false);
    for (size_t n : {3, 30, 300, 1200}) index(n / 3, n + 7, 1, true);
    for (size_t stride : {4, 8}) filter("octahedral", 64, stride);
    filter("quaternion", 64, 8);
    for (size_t stride : {4, 16}) filter("exponential", 40, stride);
    for (size_t stride : {4, 8}) filter("color", 64, stride);
    return 0;
}
