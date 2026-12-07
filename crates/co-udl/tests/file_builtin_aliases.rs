//! 파일 IO 빌트인 현지화 별칭 — 배치4 회귀 테스트.
//! BuiltinId에 파일 IO 변형 20종이 생기고 4개 언어 프로필(en/co/ja/zh)에
//! 별칭이 등록되는지 확인한다.

use co_udl::{LanguageProfile, NaturalLanguageProfile};

#[test]
fn english_file_builtins_resolve() {
    let en = LanguageProfile::english_rust().natural.functions;
    for name in [
        "read_file",
        "write_file",
        "append_file",
        "remove_file",
        "file_exists",
        "file_size",
        "read_lines",
        "write_lines",
        "copy_file",
        "list_dir",
        "make_dir",
        "remove_dir",
        "rename_file",
        "current_dir",
        "path_join",
        "base_name",
        "dir_name",
        "is_link",
        "is_dir",
        "is_file",
    ] {
        assert!(en.contains_key(name), "english missing '{name}'");
    }
}

#[test]
fn korean_file_builtins_resolve() {
    let kr = NaturalLanguageProfile::korean().functions;
    let expect = [
        ("파일읽기", "read_file"),
        ("파일쓰기", "write_file"),
        ("파일붙이기", "append_file"),
        ("파일삭제", "remove_file"),
        ("파일있나", "file_exists"),
        ("파일크기", "file_size"),
        ("줄읽기", "read_lines"),
        ("줄쓰기", "write_lines"),
        ("파일복사", "copy_file"),
        ("폴더목록", "list_dir"),
        ("폴더만들기", "make_dir"),
        ("폴더삭제", "remove_dir"),
        ("파일이름바꾸기", "rename_file"),
        ("현재폴더", "current_dir"),
        ("경로합치기", "path_join"),
        ("파일이름", "base_name"),
        ("폴더이름", "dir_name"),
        ("링크인가", "is_link"),
        ("폴더인가", "is_dir"),
        ("파일인가", "is_file"),
    ];
    assert!(!kr.is_empty());
    for (co, expected) in expect {
        let got = kr.get(co).expect(co);
        // canonical 이름과 discriminant 일치 확인
        let en = LanguageProfile::english_rust().natural.functions;
        let canon = en
            .iter()
            .find(|(_, v)| std::mem::discriminant(*v) == std::mem::discriminant(got))
            .map(|(n, _)| n.clone())
            .expect("canonical");
        assert_eq!(canon, expected, "korean '{co}'");
    }
}

#[test]
fn canonical_round_trip_file_builtins() {
    // profile_file 쌍방 매핑 — C/LLVM 별칭 치환이 의존하는 규약.
    for name in [
        "read_file",
        "write_file",
        "append_file",
        "remove_file",
        "file_exists",
        "file_size",
        "read_lines",
        "write_lines",
        "copy_file",
        "list_dir",
        "make_dir",
        "remove_dir",
        "rename_file",
        "current_dir",
        "path_join",
        "base_name",
        "dir_name",
        "is_link",
        "is_dir",
        "is_file",
    ] {
        let id = co_udl::profile_file::builtin_from_canonical(name).expect(name);
        assert_eq!(
            co_udl::profile_file::builtin_to_canonical(id),
            name,
            "round trip {name}"
        );
    }
}

// 수학 확장 배치 — BuiltinId에 10종이 추가되고 en/co 프로필에 별칭이
// 등록되는지 확인한다.
#[test]
fn math_extension_builtins_resolve() {
    use co_udl::profile_file::{builtin_from_canonical, builtin_to_canonical};

    let en = LanguageProfile::english_rust().natural.functions;
    let kr = NaturalLanguageProfile::korean().functions;

    let expect = [
        ("floor", "바닥"),
        ("ceil", "천장"),
        ("round", "반올림"),
        ("trunc", "절삭"),
        ("exp", "지수"),
        ("ln", "자연로그"),
        ("log2", "로그2"),
        ("log10", "로그10"),
        ("sin", "사인"),
        ("cos", "코사인"),
    ];
    for (canonical, korean) in expect {
        assert!(en.contains_key(canonical), "english missing '{canonical}'");
        assert!(
            kr.contains_key(korean),
            "korean missing '{korean}' ({canonical})"
        );
        let id = builtin_from_canonical(canonical).unwrap_or_else(|| panic!("{canonical}"));
        assert_eq!(builtin_to_canonical(id), canonical, "canonical round trip");
    }
}
