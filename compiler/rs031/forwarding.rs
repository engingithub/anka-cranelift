#![no_std]
extern crate alloc;
use alloc::vec::Vec;

pub struct Token(pub *const u8);
#[repr(C)]
pub struct State {
    pub token: Token,
    pub count: usize,
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn count(x: &State) -> usize {
    x.count
}

#[unsafe(no_mangle)]
pub fn nested(x: &&State) -> usize {
    count(*x)
}

#[unsafe(no_mangle)]
pub fn update(x: &mut State, n: usize) -> usize {
    let old = count(x);
    x.count = n;
    old
}

#[unsafe(no_mangle)]
pub unsafe fn cut(v: &mut Vec<Token>, n: usize) -> usize {
    let old = v.len();
    unsafe { v.set_len(n) };
    old
}

#[inline(never)]
fn invoke(f: impl FnOnce() -> usize) -> usize {
    f()
}

#[unsafe(no_mangle)]
pub fn captured(x: &State) -> usize {
    invoke(move || x.count)
}

#[unsafe(no_mangle)]
pub fn vector_len(v: &mut Vec<Token>) -> usize {
    v.as_mut_slice().len()
}

#[unsafe(no_mangle)]
pub fn vector_capacity(v: &mut Vec<Token>) -> usize {
    v.capacity()
}

#[unsafe(no_mangle)]
pub fn identity_state(x: &mut State) -> &mut State {
    x.count = 99;
    x
}

#[inline(never)]
fn pack(t: Token, n: usize) -> (Token, usize) {
    (t, n)
}

#[unsafe(no_mangle)]
pub fn regroup(t: Token, n: usize) -> (Token, usize, usize) {
    (t, n, 42)
}

#[unsafe(no_mangle)]
pub fn ungroup(t: (Token, usize, usize)) -> Token {
    t.0
}

#[unsafe(no_mangle)]
pub fn transport(t: Token, n: usize) -> Token {
    let (t, n) = pack(t, n);
    ungroup(regroup(t, n))
}

#[unsafe(no_mangle)]
pub fn two_refs(a: &&State, b: &&State) -> usize {
    count(*a) + count(*b)
}

#[unsafe(no_mangle)]
pub fn spill(token: Token, n: usize) -> Token {
    let state = State { token, count: n };
    load_token(&state)
}

#[inline(never)]
fn load_token(x: &State) -> Token {
    Token(x.token.0)
}

#[repr(C)]
pub struct Envelope {
    pub first: Token,
    pub state: State,
}

#[unsafe(no_mangle)]
pub fn projected(x: &Envelope) -> Token {
    load_token(&x.state)
}

#[inline(never)]
fn with_text<'a>(f: impl FnOnce() -> &'a str) -> &'a str {
    f()
}

#[unsafe(no_mangle)]
pub fn captured_text(text: &str) -> usize {
    with_text(|| text).len()
}

#[unsafe(no_mangle)]
pub fn project_mutable(x: &mut Envelope) -> Token {
    let token = load_token(&x.state);
    x.state.count = 42;
    token
}

#[unsafe(no_mangle)]
pub fn first_state(items: &[State]) -> *const State {
    core::ptr::NonNull::from_ref(items).cast::<State>().as_ptr()
}

#[repr(C)]
pub struct Reader<'a> {
    pub bytes: &'a [u8],
    pub position: usize,
}

#[inline(never)]
fn read_position(r: &Reader<'_>) -> usize {
    r.bytes.len() + r.position
}

#[unsafe(no_mangle)]
pub fn step_reader(r: &mut Reader<'_>) -> usize {
    let old = read_position(r);
    r.position += 1;
    old
}

#[repr(C)]
pub struct Holder<'a> {
    pub state: &'a mut State,
    pub extra: usize,
}

#[unsafe(no_mangle)]
pub fn update_held(x: &mut Holder<'_>) -> usize {
    update(x.state, 95)
}

#[repr(C)]
pub struct Stats {
    pub token: Token,
    pub counters: [usize; 2],
    pub flags: usize,
}

#[inline(never)]
fn sum_pair(pair: &[usize; 2]) -> usize {
    pair[0] + pair[1]
}

#[unsafe(no_mangle)]
pub fn counters(x: &Stats) -> usize {
    sum_pair(&x.counters)
}

#[repr(C)]
pub struct Saved<'a> {
    pub state: &'a State,
    pub first: usize,
    pub last: usize,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn save_state(x: &mut State) -> Saved<'_> {
    Saved {
        state: x,
        first: 19,
        last: 34,
    }
}

#[inline(never)]
fn fixed_reader() -> Reader<'static> {
    Reader {
        bytes: b"data",
        position: 2,
    }
}

#[unsafe(no_mangle)]
pub fn literal_count() -> usize {
    let r = fixed_reader();
    r.bytes.len() + r.position
}

#[unsafe(no_mangle)]
pub fn held_count(x: &Holder<'_>) -> usize {
    x.state.count
}

#[unsafe(no_mangle)]
pub fn maybe_state(x: &mut State, keep: bool) -> Option<&mut State> {
    if keep { Some(x) } else { None }
}

#[unsafe(no_mangle)]
pub fn null_argument(x: usize) -> usize {
    receive(x, None)
}
#[inline(never)]
fn receive(x: usize, t: Option<core::ptr::NonNull<State>>) -> usize {
    if t.is_none() { x } else { 1 }
}

#[unsafe(no_mangle)]
pub fn spilled_count(x: &mut Held) -> usize {
    let y = x.value;
    nested(&y)
}
#[repr(C)]
pub struct Held<'a> {
    pub value: &'a State,
    pub extra: usize,
}

#[unsafe(no_mangle)]
pub fn get_next(x: &mut State) -> usize {
    see(1, x)
}
#[inline(never)]
fn see(n: usize, x: &State) -> usize {
    n + x.count
}
#[unsafe(no_mangle)]
pub fn update_returned(x: &mut State, n: usize) -> usize {
    update(identity_state(x), n)
}
#[inline(never)]
fn slice_size(x: &&[u8]) -> usize {
    x.len()
}
#[unsafe(no_mangle)]
pub fn byte_count(x: &mut Reader<'_>) -> usize {
    slice_size(&x.bytes)
}
#[unsafe(no_mangle)]
pub fn same_cells(x: &core::ptr::NonNull<State>, y: &core::ptr::NonNull<State>) -> bool {
    x.as_ptr() == y.as_ptr()
}
#[unsafe(no_mangle)]
pub fn different_raw(x: &*const State, y: &*const State) -> bool {
    *x != *y
}
#[repr(C)]
pub struct OuterReader<'a> {
    pub prefix: usize,
    pub inner: Reader<'a>,
}
#[unsafe(no_mangle)]
pub fn nested_reader(r: &mut OuterReader<'_>) -> usize {
    r.prefix = 27;
    read_position(&r.inner)
}

#[repr(C)]
pub enum MixedWord {
    Number(usize, usize),
    Pointer(*const u8, usize),
}
#[inline(never)]
fn add_words(x: usize, y: usize) -> usize {
    x + y
}
#[unsafe(no_mangle)]
pub fn read_mixed(x: MixedWord) -> usize {
    match x {
        MixedWord::Number(v, n) => add_words(v, n),
        MixedWord::Pointer(p, n) => add_words((p == core::ptr::null()) as usize, n),
    }
}

#[unsafe(no_mangle)]
pub fn wrap_tag(p: *const u8) -> core::mem::MaybeUninit<*const u8> {
    core::mem::MaybeUninit::new(p)
}

#[unsafe(no_mangle)]
pub fn manual_count(x: &mut core::mem::ManuallyDrop<State>) -> usize {
    let state: &mut State = core::ops::DerefMut::deref_mut(x);
    state.count
}

#[unsafe(no_mangle)]
pub fn manual_token(x: core::mem::ManuallyDrop<State>) -> Token {
    Token(x.token.0)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose_word(x: Token, n: usize) -> Result<usize, Token> {
    if n == 0 { Err(x) } else { Ok(n) }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn forward_word(x: Result<usize, Token>) -> Result<usize, Token> {
    x
}

// Five words place the protected pair in R6:R7 and the numeric arm in
// the packet. Seven put both representations in the packet.
#[inline(never)]
fn packet_word(
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    x: Result<usize, Token>,
) -> Result<usize, Token> {
    x
}
#[inline(never)]
fn split_word(
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
    x: Result<usize, Token>,
) -> Result<usize, Token> {
    packet_word(0, 0, 0, 0, 0, 0, 0, x)
}

#[unsafe(no_mangle)]
pub fn round_word(x: Token, n: usize) -> Result<usize, Token> {
    split_word(0, 0, 0, 0, 0, forward_word(choose_word(x, n)))
}

#[inline(never)]
fn span_length(x: &[u8]) -> usize {
    x.len()
}
#[unsafe(no_mangle)]
pub fn field_span(x: &mut OuterReader<'_>) -> usize {
    span_length(x.inner.bytes)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn reverse_word(x: Token, n: usize) -> Result<Token, usize> {
    if n == 0 { Ok(x) } else { Err(n) }
}

#[unsafe(no_mangle)]
pub fn nullable_word(n: usize) -> Result<usize, *const u8> {
    Err(n as *const u8)
}

#[unsafe(no_mangle)]
pub fn choose_tag(a: Token, b: Token, flag: usize) -> Token {
    let selected = if flag == 0 { a } else { b };
    selected
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Message {
    pub token: core::ptr::NonNull<u8>,
    pub count: usize,
    pub code: usize,
    pub start: usize,
    pub end: usize,
}

#[unsafe(no_mangle)]
pub fn relay_tag(x: &Message) -> Token {
    Token(x.token.as_ptr())
}

#[unsafe(no_mangle)]
pub fn copy_tag(x: &Message) -> Token {
    // Forty logical bytes force a memcpy into a fresh temporary.
    let snapshot = *x;
    Token(snapshot.token.as_ptr())
}
#[unsafe(no_mangle)]
pub fn literal_tag(x: usize) -> Option<&'static str> {
    match x {
        0 => Some("ax"),
        1 => Some("bravo"),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub unsafe fn prefix_probe(x: &mut [u8]) -> &mut [u8; 4] {
    unsafe { &mut *(x as *mut [u8] as *mut [u8; 4]) }
}

#[inline(never)]
fn bump_field(value: &mut usize) {
    *value += 5;
}

#[unsafe(no_mangle)]
pub fn dual_borrow(token: Token, count_in: usize) -> usize {
    let mut state = State {
        token,
        count: count_in,
    };
    bump_field(&mut state.count);
    count(&state)
}

#[repr(C)]
pub struct Counters {
    token: Token,
    marker: Marker,
    counts: (usize, usize),
}

#[inline(never)]
fn add_pair(counts: &mut (usize, usize)) {
    counts.0 += counts.1;
}

#[inline(never)]
fn total(counters: &Counters) -> usize {
    counters.counts.0
}

#[inline(never)]
fn with_marker(marker: &Marker, n: usize) -> usize {
    let _copy = unsafe { core::ptr::read(marker) };
    n
}

#[unsafe(no_mangle)]
pub fn pair_borrow(token: Token, n: usize) -> usize {
    let mut state = Counters {
        token,
        counts: (n, 5),
        marker: Marker,
    };
    add_pair(&mut state.counts);
    with_marker(&state.marker, total(&state))
}
struct Marker;

#[unsafe(no_mangle)]
pub fn row_count(rows: &[&[u8]]) -> usize {
    rows.len()
}

#[unsafe(no_mangle)]
pub fn outer_borrow<'a, 'b>(cell: &'a mut &'b mut State) -> &'a mut &'b mut State {
    cell
}

#[repr(C)]
pub struct Payload(pub Token, pub usize, pub usize);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn carry_payload(p: Payload) -> impl FnOnce() -> Payload {
    move || p
}

#[unsafe(no_mangle)]
pub fn invoke_payload(p: Payload) -> Payload {
    carry_payload(p)()
}

#[repr(C)]
pub struct Packet<'a> {
    pub text: &'a str,
    pub n: usize,
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn descriptor_count(text: &&str) -> usize {
    text.len()
}
#[unsafe(no_mangle)]
pub fn split_header(bytes: &[u8], p: Packet<'_>) -> usize {
    descriptor_count(&p.text) + bytes.len()
}

/// # Safety
/// The slice must contain at least two bytes.
#[unsafe(no_mangle)]
pub unsafe fn second_byte(bytes: &[u8]) -> u8 {
    unsafe { *bytes.as_ptr().cast_mut().add(1) }
}

pub struct Handle(pub core::ptr::NonNull<u8>, pub core::marker::PhantomData<State>);

#[unsafe(no_mangle)]
pub fn wrap_handle(p: core::ptr::NonNull<u8>) -> Handle {
    Handle(p, core::marker::PhantomData)
}

#[unsafe(no_mangle)]
pub fn absent_links() -> Option<(core::ptr::NonNull<u8>, core::ptr::NonNull<u8>)> {
    None
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn read_after_slice(x: &[u8], _: (), state: &State) -> usize {
    x.len() + state.count
}

#[unsafe(no_mangle)]
pub fn pass_after_slice(x: &[u8], p: *const u8) -> usize {
    let state = State {
        token: Token(p),
        count: 39,
    };
    read_after_slice(x, (), &state)
}

#[repr(C)]
pub struct Leaf {
    pub prefix: usize,
    pub value: usize,
}

#[repr(C)]
pub struct Inner<'a> {
    pub prefix: usize,
    pub leaf: &'a Leaf,
}

#[repr(C)]
pub struct Branch<'a> {
    pub prefix: usize,
    pub inner: Inner<'a>,
}

#[repr(C)]
pub struct Tree<'a> {
    pub prefix: usize,
    pub branch: &'a Branch<'a>,
}

#[unsafe(no_mangle)]
pub fn nested_leaf(x: &[u8], tree: &Tree<'_>) -> usize {
    x.len() + tree.branch.inner.leaf.value
}

#[repr(C)]
pub struct Link<'a> {
    pub value: usize,
    pub next: &'a Link<'a>,
}

#[unsafe(no_mangle)]
pub fn follow_cycle(link: &Link<'_>) -> usize {
    link.next.next.value
}

#[repr(C)]
pub struct Row<'a> {
    pub prefix: usize,
    pub leaf: &'a Leaf,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn row_id<'a>(row: &'a Row<'a>) -> &'a Row<'a> {
    row
}

#[unsafe(no_mangle)]
pub fn row_result(row: &Row<'_>) -> usize {
    row_id(row).leaf.value
}

#[unsafe(no_mangle)]
pub fn choose_row(left: &Row<'_>, right: &Row<'_>, first: bool) -> usize {
    let row = if first { left } else { right };
    row.leaf.value
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn form_packet(text: &str) -> Packet<'_> {
    Packet { text, n: 39 }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn consume_packet(packet: Packet<'_>) -> usize {
    let first = packet.text.as_bytes().first().copied().unwrap_or(0) as usize;
    packet.n + packet.text.len() + first
}

#[unsafe(no_mangle)]
pub fn pass_packet(text: &str) -> usize {
    consume_packet(form_packet(text))
}

#[inline(never)]
fn borrowed_len(s: &&str) -> usize {
    s.len()
}

#[unsafe(no_mangle)]
pub fn optional_len(value: &Option<&str>) -> usize {
    match value {
        Some(s) => borrowed_len(s),
        None => 37,
    }
}

// Drop forces the reference into addressable storage.
#[repr(C)]
struct OnDrop<'a>(&'a mut State);

impl Drop for OnDrop<'_> {
    fn drop(&mut self) {}
}

#[unsafe(no_mangle)]
pub fn through_spill(state: &mut State) -> usize {
    let guard = OnDrop(state);
    update(guard.0, 95)
}

#[repr(transparent)]
pub struct Wrapper<'a>(pub &'a mut State);

#[unsafe(no_mangle)]
pub fn wrapped_update(value: Wrapper<'_>) -> usize {
    update(value.0, 95)
}

#[unsafe(no_mangle)]
pub fn optional_update(value: Option<&mut State>) -> usize {
    match value {
        Some(s) => update(s, 95),
        None => 71,
    }
}

#[unsafe(no_mangle)]
pub fn returned_update(value: &mut State, keep: bool) -> usize {
    match maybe_state(value, keep) {
        Some(s) => update(s, 95),
        None => 71,
    }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn number_state(x: Wrapper<'_>) -> (usize, &mut State) {
    (3, x.0)
}

#[unsafe(no_mangle)]
pub fn mixed_update(x: Wrapper<'_>) -> usize {
    update(number_state(x).1, 95)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn pair_state(x: Wrapper<'_>) -> (&mut State, *const u8) {
    (x.0, core::ptr::null())
}

#[unsafe(no_mangle)]
pub fn pair_update(x: Wrapper<'_>) -> usize {
    update(pair_state(x).0, 95)
}

#[repr(C)]
pub struct Table(pub usize, pub [core::mem::MaybeUninit<State>; 2], pub usize);

#[unsafe(no_mangle)]
pub fn array_len(x: &mut Table) -> usize {
    x.1.as_mut_slice().len()
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn cell_count(x: &mut &mut State) -> usize {
    x.count
}

#[unsafe(no_mangle)]
pub fn through_cell(x: &mut Wrapper<'_>) -> usize {
    cell_count(&mut x.0)
}

#[repr(C)]
pub struct RawLink(pub *mut RawLink, pub usize);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn pass_link(index: usize, node: core::ptr::NonNull<RawLink>) -> (*mut RawLink, usize) {
    (node.as_ptr(), index)
}

/// # Safety
/// The stored link must be non-null.
#[unsafe(no_mangle)]
pub unsafe fn forwarded_link(x: &RawLink) -> (*mut RawLink, usize) {
    let node = unsafe { core::ptr::NonNull::new_unchecked(x.0) };
    pass_link(x.1, node)
}
