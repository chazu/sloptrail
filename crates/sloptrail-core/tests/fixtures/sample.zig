const std = @import("std");

pub const Widget = struct {
    size: u32,

    pub fn area(self: Widget) u32 {
        return zig_double(self.size);
    }
};

const Shade = enum { light, dark };

pub const LIMIT: u32 = 64;
var zig_counter: u32 = 0;

pub fn zig_double(n: u32) u32 {
    return n * 2;
}

pub fn make_widget(size: u32) Widget {
    return Widget{ .size = size };
}

test "doubles" {
    _ = zig_double(21);
}
