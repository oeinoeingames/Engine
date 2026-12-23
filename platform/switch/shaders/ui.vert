#version 460

layout(location = 0) out vec2 uv;

void main() {
    vec2 corners[3] = vec2[](vec2(0.0, 0.0), vec2(2.0, 0.0), vec2(0.0, 2.0));
    uv = corners[gl_VertexID];
    gl_Position = vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0);
}
