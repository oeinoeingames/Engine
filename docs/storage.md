# 게임 데이터 저장소

`engine::storage::Storage`는 게임마다 이름을 정해 쓰는 작은 키·바이트 저장소다. 설정, 진행도, 점수, 사용자가 편집한 프리셋을 같은 API로 읽고 쓴다. 파일 형식과 진행 규칙은 게임이 결정한다. 리듬 예제는 최고 점수 JSON을 `score`라는 키에 넣는다.

## Rust API

```rust
use engine::storage::{Error, Storage};

fn update_settings(store: &mut Storage) -> Result<(), Error> {
    store.transaction(|edit| {
        edit.put("settings/lang", "한국어".as_bytes())?;
        edit.put("settings/volume", &0.8f32.to_le_bytes())?;
        edit.remove("old.volume");
        Ok(())
    })?;
    assert_eq!(store.get("settings/lang"), Some("한국어".as_bytes()));
    Ok(())
}

fn run() -> Result<(), Error> {
    let mut sandbox = Storage::memory(1024)?;
    update_settings(&mut sandbox)?;
    let mut game = Storage::open("orbit", 1024 * 1024)?;
    update_settings(&mut game)
}
```

- `Storage::memory(limit)`은 실행할 때마다 빈 상태에서 시작한다. `Storage::directory(path, limit)`는 데스크톱에서 테스트 디렉터리를 지정할 때 쓴다. `Storage::open(namespace, limit)`은 플랫폼별 사용자 저장 위치를 고른다.
- `get`은 빌린 바이트 슬라이스를 돌려준다. `contains`와 `keys`로 조회한다. `put`과 `remove`는 한 번씩 반영한다. 여러 키를 함께 바꿀 때 `transaction` 안에서 `?`로 오류를 전달하면 전체 변경이 취소된다.
- 값이 바뀌면 완성된 한 세대를 직렬화한다. 변경되지 않은 값은 트랜잭션 중에 참조를 공유한다. 쓰기 비용에는 전체 데이터의 직렬화와 파일 입출력이 포함된다. 체크포인트나 설정 확정 시 묶어서 기록한다. 오디오 콜백에서 호출하지 않는다.
- 네임스페이스는 ASCII 영문·숫자·`-`·`_`로 1~48바이트다. 키는 제어 문자가 없는 UTF-8 문자열로 1~128바이트다. 키 안의 `/`는 일반 문자다. 저장소당 최대 4,096개까지 담는다. `used_bytes`는 키와 값의 바이트 합계이며 허용 한도는 1바이트 이상 32MiB 이하다. 파일 헤더와 작업 중인 메모리 비용은 별도다. 대용량 게임 자산은 에셋 팩에 둔다.

## 고장 복구

| 플랫폼 | 위치 |
|---|---|
| macOS | `~/Library/Application Support/Relay/<이름>/data.0`, `data.1` |
| devkitPro / libnx | `sdmc:/switch/relay/<이름>.0`, `<이름>.1` |
| Windows의 Rust 저장소 | `%LOCALAPPDATA%/Relay/<이름>/` |
| 웹 | `localStorage`의 `relay/<이름>/<번호>` |
| 그 밖의 std 호스트 | `$XDG_DATA_HOME/Relay/<이름>/`, 기본값 `~/.local/share/Relay/<이름>/` |

두 파일을 교대로 교체한다. `RELAYKV1` 헤더, 세대 번호, 각 키·값의 크기와 체크섬을 확인하고 유효한 최신 세대를 고른다. `generation()`은 세대 번호를, `recovered()`는 손상된 파일을 발견하고 다른 유효한 세대에서 연 경우를 알려 준다. 두 세대 모두 손상되면 `Error::Corrupt`를 반환한다. 복구할 때는 두 파일을 함께 보관한다. 체크섬은 쓰기 중단과 우발적 손상을 찾는 용도다. 저장값은 암호화하지 않는다.

데스크톱은 쓰기 잠금을 잡고 현재 세대와 체크섬을 비교한다. 다른 작성자가 먼저 변경했다면 `Error::Stale`이므로 다시 열고 바꿀 항목을 재적용한다. Switch에서는 게임 스레드 하나가 작성한다. 용량이 가득 차거나 더 작은 한도로 열면 `Error::Quota`를 반환한다. 사용 가능한 이전 세대로 임의로 되돌아가지 않는다.

## CLI와 게임 통합 테스트

```sh
./engine storage --dir dist/test-store put settings/lang 한국어 --json
./engine test --headless --storage-dir dist/test-store --json
./engine storage --dir dist/test-store list --json
./engine storage --dir dist/test-store get score --json
./engine replay examples/night-relay/replays/restart.json --storage-dir dist/test-store --json
./engine storage --dir dist/test-store put input --file examples/night-relay/replays/perfect.json
./engine storage --dir dist/test-store get input --out dist/input.json
./engine storage --dir dist/test-store remove input
```

`--quota` 단위는 바이트이고 CLI 기본값은 1MiB다. 실제 플레이 중 생성된 키는 `./engine storage --namespace night-relay list --json`으로 조회한다. 기본 Night Relay의 2D·3D·경량판은 같은 저장소를 쓰며 다른 제목과 채보는 `relay-<16자리 식별자>`로 구분한다.

테스트와 리플레이는 별도 지정이 없으면 실제 점수에 접근하지 않는다. `--storage-dir`은 해당 폴더만 사용한다. 이전 JSON 기반 테스트에는 `--save scores.json`을 계속 쓸 수 있다. 기본 사용자 저장소에 기록한 세대가 없을 때만 옛 점수 파일을 읽으므로 새 저장소에서 지운 점수를 다시 가져오지 않는다.
