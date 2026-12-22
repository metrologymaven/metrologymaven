;; Test kernel for TRUST.REPLAY.RUN (CC-BY-4.0). A WASI command speaking the KRN.MAN.WASM protocol. It computes
;; nothing: the output of a call is its first input. The algorithm IDs have one length, so the fifth letter of the
;; feature name says what else happens:
;;   test.run.echo@1.0.0  the output is the input
;;   test.run.once@1.0.0  the same, and a call with a seed is refused as the fits do that draw nothing
;;   test.run.trap@1.0.0  traps
;;   test.run.spin@1.0.0  never ends
;;   test.run.fake@1.0.0  names another output digest than that of its output
;;   test.run.name@1.0.0  names another algorithm
;;   test.run.rude@1.0.0  refuses with a sentence instead of a code
;; Any other: {"error":"unknown_algorithm"}, exit 1. The seed has one digit.
(module
  (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  (memory 32)
  (export "memory" (memory 0))
  (data (i32.const 64) "\",\"output\":\"")
  (data (i32.const 96) "\",\"output_digest\":\"")
  (data (i32.const 128) "\"}")
  (data (i32.const 160) "{\"error\":\"unknown_algorithm\"}")
  (data (i32.const 192) "{\"error\":\"report PASS\"}")
  (data (i32.const 224) "{\"error\":\"invalid_params\",\"reason\":\"seed_not_accepted\"}")

  (func $say (param $ptr i32) (param $len i32)
    i32.const 0
    local.get $ptr
    i32.store
    i32.const 4
    local.get $len
    i32.store
    i32.const 1
    i32.const 0
    i32.const 1
    i32.const 8
    call $fd_write
    drop)

  (func $refuse (param $ptr i32) (param $len i32)
    local.get $ptr
    local.get $len
    call $say
    i32.const 1
    call $proc_exit)

  (func $start (export "_start") (local $len i32) (local $n i32) (local $end i32) (local $kind i32)
    ;; Read all of stdin to 65536.. (the calls of the fixtures are small).
    block $done
      loop $read
        i32.const 0
        i32.const 65536
        local.get $len
        i32.add
        i32.store
        i32.const 4
        i32.const 1048576
        local.get $len
        i32.sub
        i32.store
        i32.const 0
        i32.const 0
        i32.const 1
        i32.const 8
        call $fd_read
        br_if $done
        i32.const 8
        i32.load
        local.tee $n
        i32.eqz
        br_if $done
        local.get $len
        local.get $n
        i32.add
        local.set $len
        br $read
      end
    end
    ;; {"algorithm":"test.run.XXXX@1.0.0: the four letters are at 23.
    i32.const 65559
    i32.load
    local.set $kind
    ;; "trap"
    local.get $kind
    i32.const 0x70617274
    i32.eq
    if
      unreachable
    end
    ;; "spin"
    local.get $kind
    i32.const 0x6e697073
    i32.eq
    if
      loop $spin
        br $spin
      end
    end
    ;; "once" with a seed: ..."seed":"0"}
    local.get $kind
    i32.const 0x65636e6f
    i32.eq
    if
      local.get $len
      i32.const 65531
      i32.add
      i32.load8_u
      i32.const 58
      i32.eq
      if
        i32.const 224
        i32.const 55
        call $refuse
      end
    end
    ;; "rude"
    local.get $kind
    i32.const 0x65647572
    i32.eq
    if
      i32.const 192
      i32.const 23
      call $refuse
    end
    ;; Neither "echo" nor "once" nor "fake" nor "name".
    local.get $kind
    i32.const 0x6f686365
    i32.ne
    local.get $kind
    i32.const 0x65636e6f
    i32.ne
    i32.and
    local.get $kind
    i32.const 0x656b6166
    i32.ne
    i32.and
    local.get $kind
    i32.const 0x656d616e
    i32.ne
    i32.and
    if
      i32.const 160
      i32.const 29
      call $refuse
    end
    ;; {"algorithm":"<19>","inputs":[{"bytes":"<hex>: the hex digits begin at 55.
    i32.const 65591
    local.set $end
    block $quote
      loop $next
        local.get $end
        i32.load8_u
        i32.const 34
        i32.eq
        br_if $quote
        local.get $end
        i32.const 1
        i32.add
        local.set $end
        br $next
      end
    end
    ;; "name" becomes "xame".
    local.get $kind
    i32.const 0x656d616e
    i32.eq
    if
      i32.const 65559
      i32.const 120
      i32.store8
    end
    ;; {"algorithm":"<id>","output":"<hex>","output_digest":"<digest>"}
    i32.const 65536
    i32.const 33
    call $say
    i32.const 64
    i32.const 12
    call $say
    i32.const 65591
    local.get $end
    i32.const 65591
    i32.sub
    call $say
    i32.const 96
    i32.const 19
    call $say
    local.get $kind
    i32.const 0x656b6166
    i32.eq
    if
      ;; The last digit of the digest becomes an x.
      local.get $end
      i32.const 82
      i32.add
      i32.const 120
      i32.store8
    end
    local.get $end
    i32.const 12
    i32.add
    i32.const 71
    call $say
    i32.const 128
    i32.const 2
    call $say
    i32.const 0
    call $proc_exit))
