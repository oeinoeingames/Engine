# 영상 재생

소리 없는 영상을 게임이 정한 시간에 맞춰 보여 준다. 소리는 게임의 오디오로 낸다. macOS(AVFoundation), Windows(Media Foundation), Switch(FFmpeg)와 웹에서 동작하고, 다른 플랫폼에서는 `Video::open`이 `None`을 돌려준다.

## 리듬 게임의 BGA

```toml
[assets]
video = "assets/bga.mp4"
```

플레이와 일시정지 중에 노트 뒤에 그린다. 시간은 곡의 샘플 위치라서 일시정지와 재시작을 따로 맞추지 않는다. 영상이 곡보다 짧으면 마지막 화면을 유지한다. 3D 무대에서는 그리지 않는다. 파일을 열 수 없으면 기존 배경을 쓴다.

영상은 pak에 넣지 않고 함께 배포한다. `./engine run --project`는 프로젝트의 파일을 읽고, macOS 빌드는 앱의 `Resources`, Windows 빌드는 ZIP의 `video.mp4`, Switch 빌드는 NRO의 RomFS에 담는다. `--pak`으로 실행하면 영상 없이 동작한다.

## Switch의 하드웨어 디코딩

H.264는 먼저 영상 엔진(`nvtegra`)으로 디코딩하고, 열 수 없거나 디코딩 오류가 나면 마지막 화면 위치부터 CPU로 이어 간다. Ryujinx에서는 B-프레임이 있는 영상이 오류를 냈고 `-bf 0`으로 만든 영상은 오류가 없었다. 실기에서는 B-프레임이 있는 720p30 H.264도 곡 끝까지 하드웨어 디코딩이 유지됐다. 따라서 B-프레임 문제는 에뮬레이터에서만 확인된 것이다. 디코딩은 게임이 첫 화면을 요청한 뒤에 시작한다. 영상을 여는 즉시 시작하면 Ryujinx에서 하드웨어 디코딩이 실패했다. 그래픽 초기화 전이었기 때문으로 추정한다.

## 화면의 타이밍 그래프

Windows는 Direct3D 11 영상 장치(DXVA)에서 디코딩·크기 조절을 하고, 장치를 열 수 없거나 도중에 실패하면 CPU로 이어 간다. `RELAY_VIDEO_DECODER=cpu`는 CPU를 강제한다. Windows에 포함된 Media Foundation을 쓰므로 함께 배포할 DLL은 없다(Media Foundation이 빠진 N 에디션은 Media Feature Pack이 필요하다). `winpc`(Intel UHD 770)에서 720p60 H.264 한 곡을 연속 디코딩했을 때 프레임당 CPU 시간은 HW 약 0.25ms, CPU 약 5ms였고 HW의 프레임당 경과 시간은 약 2.2ms였다.

`make ... OVERLAY=1`로 만든 NRO는 화면 위에 최근 120프레임의 간격 그래프, FPS·p95·최댓값, 디코더 종류(HW·CPU)와 디코딩 시간, 표시하지 못한 영상 프레임 수를 그린다. `VIDEO_SOFTWARE=1`은 비교용으로 CPU 디코딩을 강제한다. 게임 코드에서는 `engine::framegraph::FrameGraph`를 직접 쓸 수 있다.

## Ogg 소리 디코딩

Switch에서 FFmpeg를 링크한 빌드는 메모리의 Ogg Opus·Vorbis를 48kHz 스테레오 `f32` 인터리브로 풀 수 있다. 다른 플랫폼과 FFmpeg가 없는 빌드에서는 `None`이다. 짧은 키음은 `engine::ogg::decode(bytes)`로 한 번에 푼다. 미리듣기처럼 긴 파일은 `Ogg::open`으로 열고 틱마다 `read_into`로 나눠 푼다. 호출은 부른 스레드에서 디코딩한다.

## 게임 코드에서 사용

```rust,ignore
let mut video = engine::video::Video::open(c"assets/intro.mp4", 1280, 720);
// 매 프레임. time_ns는 곡 위치, 경과 시간, 또는 반복용 `elapsed % video.duration_ns()`.
if let Some(pixels) = video.as_mut().and_then(|v| v.frame_at(time_ns)) {
    canvas.pixels_mut().copy_from_slice(pixels); // 크기는 open에 준 값과 같아야 한다.
}
```

`frame_at`은 디코더를 기다리지 않는다. 늦으면 이전 화면을 유지하고, 시간이 뒤로 가거나 1초 넘게 앞서면 탐색한다. 탐색 중에는 `None`이다.

## Switch 빌드

`engine build --target switch`는 영상이 있을 때만 FFmpeg를 링크한다. `engine::ogg`의 Ogg Opus·Vorbis 디코더도 이 FFmpeg를 쓰므로, 영상이 없는 게임이 쓰려면 짧은 영상이라도 `VIDEO=`로 줘야 한다. `make`를 직접 쓸 때는 `VIDEO=<mp4>`를 준다. 크기는 영상 파일 외에 약 14MB 늘어난다. devkitPro의 FFmpeg는 `--enable-gpl`로 빌드돼 있어, 영상을 포함한 NRO를 배포하면 GPL v2 이상의 조건이 적용된다. 같은 빌드에 `nvtegra` 하드웨어 디코딩이 켜져 있지만 지금 구현은 사용하지 않는다.

권장 형식은 H.264, 1280×720, 30fps다. 독립 Rust SDK 게임의 패키징은 아직 영상 파일을 담지 않는다.
