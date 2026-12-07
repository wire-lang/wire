`timescale 1ns / 1ns
module Ops (
    input wire [7:0] a,
    input wire [7:0] b,
    input wire signed [7:0] c,
    input wire signed [7:0] d,
    input wire [2:0] n,
    input wire [69:0] w,
    input wire [69:0] v,
    output wire [7:0] y0,
    output wire [17:0] y1,
    output wire signed [7:0] y2,
    output wire y3,
    output wire [7:0] y4,
    output wire signed [15:0] y5,
    output wire [69:0] y6,
    output wire [7:0] y7,
    output wire signed [7:0] y8
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    wire [7:0] _t2 = $unsigned(c);
    wire [7:0] _t3 = $unsigned(d);
    wire _t60 = $signed(_t2) < $signed(_t3);
    wire [8:0] _t16 = {1'b0, a};
    wire [8:0] _t17 = {1'b0, b};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t21 = _t16 - _t17;
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t32 = _t3 == 8'd0;
    wire [8:0] _t34 = {{1{_t2[7]}}, _t2};
    wire [8:0] _t35 = {{1{_t3[7]}}, _t3};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] q = _t32 ? 9'd0 : $unsigned($signed(_t34) / $signed(_t35));
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t45 = $unsigned($signed(_t34) % $signed(_t35));
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] r = _t32 ? 8'd0 : _t45[7:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [15:0] _t67 = {a, b} >> n;
    /* verilator lint_on UNUSEDSIGNAL */
    assign y0 = _t60 ? (a + b) >> n : (a - b) << n;
    assign y1 = {1'b0, {8'd0, _t16 + _t17} * {9'd0, _t21[7:0]}} + {1'b0, {9'd0, a}};
    assign y2 = $signed($unsigned($signed(q[7:0] + r) >>> n));
    assign y3 = (_t60 != (a < b)) | (($signed(_t3) <= $signed(_t2)) & (a <= b));
    assign y4 = _t67[11:4] ^ ({b[7:4], a[3:0]} + ({a[n], 7'd0} | b >> 1));
    assign y5 = $signed({{8{_t2[7]}}, _t2} * 16'd3 - {{8{_t3[7]}}, _t3});
    assign y6 = (w + v) ^ w >> n ^ ((v << n) - 70'h2aaaaaaaaaaaaaaaaa);
    assign y7 = (w < v) == a[0] ? w[69:62] + a : ~b + 8'd1;
    assign y8 = $signed($unsigned($signed(_t2) >>> n) + (_t3 << n));
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
