# Relay 성능과 그래픽 검사 예제

압축을 풀고 **`profile/report.html`** 을 브라우저로 연다. 모든 차트와 그래픽 레이어가 HTML 안에 들어 있다. 별도 서버나 설치가 필요 없다.

1. **성능**에서 CPU와 GPU 시간을 살펴본다. 가장 느린 프레임을 선택하고 업데이트, 장면 준비, 그리기, 제출, 오디오와 사용자 측정 구간을 확인한다.
2. **그래픽**은 Observatory의 20번 프레임이다. 마우스로 픽셀을 누른 뒤 화살표 키로 한 칸씩 이동한다. 반사, 발광, 노멀, 겹침, 삼각형 ID와 텍스처를 비교한다. 수치는 CPU 기준 화면에서 계산한다.
3. **메모리**에서 기준 프레임과 현재 프레임을 선택한다. 프로세스, GPU와 개별 버퍼는 측정 범위가 겹칠 수 있다. 합계로 보지 않는다.
4. **프레임**에서 비용순으로 정렬하고 JSON과 CSV를 내려받는다.

| 경로 | 데이터 |
|---|---|
| `profile/frame.ram` | 20번 프레임의 초기화된 엔진 버퍼 7개. UI, 정점, 텍스처, 환경과 메타데이터 |
| `profile/graphics/` | 진단 이미지와 24비트 깊이·삼각형 번호·겹침 데이터 |
| `profile/trace.json` | Chrome Trace 형식의 시간선 |
| `observatory.png`, `linear.pfm` | 같은 장면의 Metal 미리보기와 선형 부동소수점 캡처. 물리 화면 휘도는 측정하지 않았다. |
| `model.png`, `wavefront.png` | 같은 Blender 프로젝트에서 내보낸 애니메이션 GLB와 정적 OBJ 예제 |
| `lan-rooms.png` | SDK의 로컬 서버 검색 화면. 주소는 루프백 예제다. |
| `device-profile-2d/report.html`, `device-profile-3d/report.html` | Mac Core Audio 출력 시계에서 무음으로 한 곡씩 실행한 기록. 합성 입력, 그래픽 복사 생략, GPU 통합 측정 |
| `device-summary.json`, `checks.json` | 장치 검사와 예제 검증 결과 |

## 덤프로 다시 렌더링하기

Mac 앱 압축본과 이 예제를 같은 위치에 풀고 `Relay-Tools` 폴더에서 실행한다. 또는 소스 SDK의 `./engine` 경로를 사용한다.

```sh
../Relay/engine dump inspect profile/frame.ram --json
../Relay/engine dump pixel profile/frame.ram 320 180 --json
../Relay/engine dump render profile/frame.ram --view reflection --capture reflection.png
../Relay/engine analyze profile --dump profile/frame.ram --out regenerated
open regenerated/report.html
```

표본의 0~4번 프레임은 워밍업으로 통계에서 제외했다. `--ram-dump`를 켠 프레임에는 복사 비용이 포함된다. 성능 회귀를 비교할 때는 두 실행의 캡처 방식과 워밍업을 일치시킨다. 다른 게임의 덤프와 보고서에도 게임 화면과 텍스처가 포함될 수 있다.
