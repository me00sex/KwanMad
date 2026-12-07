# 표준 라이브러리 배치 1 — 문자열 빌트인 설계 (짧은 설계)

> 승인된 접근: 배치 1(문자열 10개)부터, 배치 순서 1→2→3→4는 별도 승인으로 반복.

## 의도와 이유
표준 라이브러리가 완성도 격차 최대 영역(24개 빌트인). 문자열은 사용 빈도 최대이고
구현 패턴이 이후 배치(컬렉션·수학)의 템플릿이 된다.

## 접근 방식 비교
1. **char 기반 (선택)** — 모든 문자열 연산은 Unicode 스칼라(char) 단위. 인덱스·검색·
   분할 전부 char 인덱스. 한국어가 1등 언어인 프로젝트이므로 byte 인덱스 노출 금지.
2. byte 기반 (기각) — 한글 substring이 깨지는 함정.
3. grapheme cluster 기반 (기각) — `unicode-segmentation` 의존 가능하지만, 합성 문자
   규칙이 사용자 기대(char당 1글자)와 어긋나는 경우가 많고 성능 비용.

## 확장 빌트인 10개 — 시그니처와 의미 (규격)

| 이름 | 한글 별칭 | 시그니처 | 의미 (엣지 포함) |
|---|---|---|---|
| `upper` | 대문자 | `(s: Str) -> Str` | 유니코드 대문자화 |
| `lower` | 소문자 | `(s: Str) -> Str` | 유니코드 소문자화 |
| `trim` | 공백제거 | `(s: Str) -> Str` | 양끝 공백 제거 |
| `replace` | 바꾸기 | `(s, from: Str, to: Str) -> Str` | 전부 교체. `from == ""` → 런타임 오류 |
| `starts_with` | 시작하는가 | `(s, p: Str) -> Bool` | 접두 검사 |
| `ends_with` | 끝나는가 | `(s, p: Str) -> Bool` | 접미 검사 |
| `index_of` | 찾기 | `(s, needle: Str) -> Int` | needle의 첫 등장 **char 인덱스**, 없으면 -1 |
| `char_at` | 글자 | `(s: Str, i: Int) -> Str` | i번째 char 1문자열. i<0이면 len+i(리스트 음수 인덱스와 동일), 범위 밖 → 런타임 오류 |
| `substring` | 부분문자열 | `(s: Str, start: Int, count: Int) -> Str` | char 인덱스. start<0 또는 count<0 → 오류; start/count가 len 초과 시 clamp. 빈 결과 허용 |
| `repeat` | 반복 | `(s: Str, n: Int) -> Str` | n번 반복. n<0 → 오류. n=0 → "" |

## 터치 포인트 (빌트인 1개 추가 = 6곳)
1. `co-udl` — BuiltinId 변형 10개 + english_rust/korean/japanese 프로필 별칭
2. `co-interpreter` — 등록(lib.rs `b("upper", 1, …)`) + eval.rs 의미
3. `co-vm` — value.rs Builtin enum + interpreter.rs 테이블·의미
4. `co-typecheck` — 타입 서명 등록
5. `co-llvm` — emitter 디스패치 + runtime.rs IR 헬퍼(char 슬라이싱은 IR에서
   UTF-8 인코딩 필요 — 기존 co:str_bytes/co:print 패턴 재사용)
6. `co-cbackend` — C 코드 방출(C는 char 기반 헬퍼 함수 추가)

## 제약
- TDD: 각 의미 행마다 실패 테스트 먼저.
- 최종 검증: 배치 전체를 도는 하나의 e2e 프로그램을 인터프리터/VM/LLVM/C 4백엔드로
  실행해 동일 출력 확인 (cli.rs 기존 c_backend_* parity 테스트 패턴).
- 워크스페이스 재포맷 금지. 커밋은 사용자 지시 시만.

## 빌더에게 남기는 것
- LLVM IR에서 char 인덱스→byte 오프셋 계산의 성공 패턴(기존 display/co:len 참조).
- korean-python 등 들여쓰기 프로필과 무관 — 별칭은 코드 프로필에만 추가.
