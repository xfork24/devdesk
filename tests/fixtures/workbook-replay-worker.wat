;; Synthetic workbook service with the native worker protocol. Replies preserve the
;; JSON-RPC id and reuse the final file identifier from the Host's file receipt.
(module
  (memory (export "memory") 2)
  (global $end (mut i32) (i32.const 2048))
  (data (i32.const 20) "\"id\":\"")
  (data (i32.const 170) "\"method\":\"describe\"")
  (data (i32.const 320) "\"file_id\":\"")
  (data (i32.const 470) "\"unstable\":true")
  (data (i32.const 620) "{\"jsonrpc\":\"2.0\",\"id\":\"")
  (data (i32.const 770) "\",\"result\":{\"api\":2,\"handlers\":[\"demo.stock\"]}}")
  (data (i32.const 920) "\",\"result\":{\"state\":{},\"effect\":{\"kind\":\"file\",\"name\":\"stock.txt\",\"content\":\"Count\\n7\\n")
  (data (i32.const 1070) "\"}}}")
  (data (i32.const 1220) "\",\"result\":{\"state\":null,\"effect\":{\"kind\":\"complete\",\"files\":[\"")
  (data (i32.const 1370) "\"],\"result\":{\"detail\":\"")
  (data (i32.const 1670) "\"receipt\":")
  (data (i32.const 1520) "\"}}}}")

  (func (export "devdesk_alloc") (param i32) (result i32) (i32.const 4096))

  ;; Find a JSON marker in the Host's compact protocol message.
  (func $after (param $input i32) (param $len i32) (param $marker i32) (param $size i32) (result i32)
    (local $offset i32)
    (local $n i32)
    (block $absent
      (loop $scan
        (br_if $absent (i32.gt_u (i32.add (local.get $offset) (local.get $size)) (local.get $len)))
        (local.set $n (i32.const 0))
        (block $next
          (loop $compare
            (if (i32.eq (local.get $n) (local.get $size))
              (then (return (i32.add (local.get $input) (i32.add (local.get $offset) (local.get $size))))))
            (br_if $next (i32.ne
              (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $offset) (local.get $n))))
              (i32.load8_u (i32.add (local.get $marker) (local.get $n)))))
            (local.set $n (i32.add (local.get $n) (i32.const 1)))
            (br $compare)))
        (local.set $offset (i32.add (local.get $offset) (i32.const 1)))
        (br $scan)))
    (i32.const 0))

  (func $quoted_length (param $start i32) (result i32)
    (local $n i32)
    (block $end_quote
      (loop $count
        (br_if $end_quote (i32.eq (i32.load8_u (i32.add (local.get $start) (local.get $n))) (i32.const 34)))
        (local.set $n (i32.add (local.get $n) (i32.const 1)))
        (br $count)))
    (local.get $n))

  (func $append (param $start i32) (param $len i32)
    (memory.copy (global.get $end) (local.get $start) (local.get $len))
    (global.set $end (i32.add (global.get $end) (local.get $len))))

  (func (export "devdesk_handle") (param $input i32) (param $len i32) (result i64)
    (local $id i32)
    (local $file i32)
    (local $receipt i32)
    (global.set $end (i32.const 2048))
    (local.set $id (call $after (local.get $input) (local.get $len) (i32.const 20) (i32.const 6)))
    (call $append (i32.const 620) (i32.const 23))
    (call $append (local.get $id) (call $quoted_length (local.get $id)))
    (if (call $after (local.get $input) (local.get $len) (i32.const 170) (i32.const 19))
      (then (call $append (i32.const 770) (i32.const 47)))
      (else
        (local.set $receipt (call $after (local.get $input) (local.get $len) (i32.const 1670) (i32.const 10)))
        (local.set $file (call $after (local.get $receipt)
          (i32.sub (i32.add (local.get $input) (local.get $len)) (local.get $receipt))
          (i32.const 320) (i32.const 11)))
        (if (local.get $file)
          (then
            (call $append (i32.const 1220) (i32.const 63))
            (call $append (local.get $file) (call $quoted_length (local.get $file)))
            (call $append (i32.const 1370) (i32.const 23))
            (call $append (local.get $file) (call $quoted_length (local.get $file)))
            (call $append (i32.const 1520) (i32.const 5)))
          (else
            (call $append (i32.const 920) (i32.const 87))
            ;; Introduce new bytes on every unstable execution.
            (if (call $after (local.get $input) (local.get $len) (i32.const 470) (i32.const 15)) (then (call $append (local.get $id) (call $quoted_length (local.get $id)))))
            (call $append (i32.const 1070) (i32.const 4))))))
    (i64.or (i64.const 8796093022208) (i64.extend_i32_u (i32.sub (global.get $end) (i32.const 2048)))))
)
