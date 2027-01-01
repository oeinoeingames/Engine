# 웹에서 실행하기

게임을 WebAssembly로 빌드해 브라우저의 `<canvas>`에서 실행한다. 게임 코드와 C ABI는 다른 플랫폼과 같고, `platform/web`의 JavaScript 호스트가 WebGL2, Web Audio, 입력, 저장을 맡는다. wasm-bindgen이나 Emscripten은 쓰지 않는다.

```sh
rustup target add wasm32-unknown-unknown
./engine doctor --target web

./engine build --project examples/signal-run --target web
./engine build --project examples/signal-run --target web-lib
```

| 대상 | 결과 | 용도 |
|---|---|---|
| `web` | `dist/<이름>.html` | 파일 하나로 끝난다. 더블클릭해서 열거나 정적 호스팅에 올린다 |
| `web-lib` | `dist/<이름>-web/` | `.wasm`과 ES 모듈. 직접 만든 페이지의 canvas에 붙인다 |

`engine.toml`을 쓰는 리듬 게임도 같은 명령으로 빌드한다. `web`은 `game.pak`까지 HTML에 넣고, `web-lib`은 옆에 둔다.

## 내 페이지에 붙이기

`web-lib` 폴더에는 `<이름>.wasm`, `relay.js`, 타입 선언 `relay.d.ts`, 글꼴 라이선스, 동작하는 `example.html`이 들어 있다. 모듈과 wasm은 HTTP로 제공해야 한다.

```html
<canvas id="game" style="width: 100%; aspect-ratio: 16 / 9"></canvas>
<script type="module">
  import { start } from './relay.js';

  const game = await start({
    canvas: document.getElementById('game'),
    wasm: './signal-run.wasm',
    // pack: './game.pak',        engine.toml 게임에만 필요하다
    onExit: (error) => {},     // 게임이 끝나면 한 번 호출한다. 정상 종료면 null
  });
  game.pause();
  game.resume();
  game.stop();
</script>
```

- `wasm`과 `pack`에는 URL 대신 `Response`, `ArrayBuffer`, `Uint8Array`나 그 Promise를 줄 수 있다. 번들러를 쓰면 번들러가 돌려준 URL을 넘긴다.
- 2D는 WebGL2로 그린다([GPU 2D 그리기](gpu-2d.md)). `gpuQuads: false`를 주면 CPU로 칠한다.
- 해상도는 canvas의 CSS 크기와 기기 배율을 따른다. 상한은 2560×1440이다. `ui: false` 게임은 비율을 유지하고 남는 곳을 검게 둔다.
- 키보드는 canvas에 포커스가 있을 때만 받는다. 페이지의 다른 입력란에는 영향을 주지 않는다.
- 브라우저는 클릭이나 키 입력 전까지 소리를 막는다. 버튼을 누를 때 `start()`를 부르면 처음부터 소리가 난다.
- 한 페이지에서 여러 게임을 함께 실행할 수 있다. `stop()` 뒤에는 같은 canvas에서 다시 시작할 수 있다.
- 게임이 선언한 wasm import 모듈(예: 자원 스트리밍)은 `imports(memory)` 옵션으로 넘긴다.
- 게임이 `Video::open`에 넘긴 경로는 URL로 읽는다. 다른 곳에 두었으면 `video: path => url` 옵션으로 바꾼다.
- 저장 위치는 `localStorage`다. `storage` 옵션에 `getItem`과 `setItem`이 있는 객체를 주면 바꿀 수 있다.

## 게임 코드에서 주의할 점

- `host::run`은 돌아오지 않는다. 브라우저의 이벤트 루프로 제어를 넘기므로 그 뒤의 코드와 `Drop`은 실행되지 않는다. 저장은 게임 안에서 끝낸다.
- `std::process::id()`, `std::time::Instant`, `SystemTime`, 스레드와 파일은 브라우저에서 패닉하거나 오류를 낸다. 시드는 `engine::random::seed()`로 받는다.
- 플랫폼 조건에는 `target_family = "wasm"`을 쓴다. 예: `#[cfg(any(target_os = "macos", windows, target_family = "wasm"))]`
- UDP 소켓이 없어 LAN 방 찾기와 접속은 `Error::Io`를 돌려준다.
- 패닉 메시지는 콘솔과 `onError`, `onExit`에 전달된다.

## 다른 플랫폼과 다른 점

- `mouse_look`은 Pointer Lock을 쓴다. 브라우저 규칙상 클릭이나 키 입력 뒤에 포인터가 고정되고, Esc를 누르면 고정이 풀리면서 게임에 `Back`이 전달된다.
- F1~F12, Command·Alt 조합은 브라우저가 처리한다. Ctrl+W는 막을 수 없어 `web` 페이지는 실행 중 창을 닫을 때 확인을 받는다.
- 오디오는 AudioWorklet에서 믹스한다. worklet은 같은 wasm을 한 번 더 인스턴스화하고, 게임이 새로 보낸 명령과 음악만 메시지로 받는다. `SharedArrayBuffer`를 쓰지 않아 COOP/COEP 헤더가 필요 없고 `file://`에서도 동작한다. 소리는 다음 렌더 구간부터 나가며, 게임은 다음 프레임에 입력을 처리하므로 그 대기는 남는다. 게임의 정적 데이터와 클립은 worklet 메모리에도 한 벌 더 있다.
- `start()`의 `wasm`에 컴파일한 `WebAssembly.Module`을 주면 worklet을 쓰지 못한다(브라우저가 worklet으로 넘기지 못한다). URL, `Response`, 바이트를 준다.
- worklet을 쓸 수 없으면(위의 경우, 보안 컨텍스트가 아닌 페이지, `data:`와 `blob:` 스크립트를 막는 CSP, `audioWorklet: false`) 메인 스레드에서 25ms 앞서 믹스한다. 언더런이 생기면 여유를 200ms까지 늘리고, 2초 동안 끊기지 않을 때마다 20%씩 되돌린다. 100ms 넘게 페이지가 멈춘 때의 언더런은 여유를 늘리지 않는다.
- `game.stats.audioWorklet`은 worklet이 믹스하는지 알려 준다. `musicUnderruns`는 worklet에서 게임이 음악을 제때 쓰지 못한 프레임 수다. 음악을 조금만 앞서 쓰는 게임은 프레임이 밀릴 때 이 값이 늘 수 있다.
- 영상은 `<video>`가 디코딩하며 소리는 끈다. 파일은 HTML에 넣지 않으므로 HTTP로 제공한다. 탐색하려면 서버가 `Range` 요청을 받아야 하고, 다른 출처라면 CORS를 허용해야 한다. `file://`에서는 영상이 나오지 않을 수 있다.
- HDR 출력, 프로파일러와 캡처는 지원하지 않는다. 검증에는 `./engine test`를 쓴다.
- 최소 버전은 `DecompressionStream`과 WebAssembly SIMD를 지원하는 Chrome 91, Firefox 113, Safari 16.4다.
