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
    wire [7:0] c_u = $unsigned(c);
    wire [7:0] d_u = $unsigned(d);
    wire y0_t0 = $signed(c_u) < $signed(d_u);
    wire [8:0] y1_t0 = {1'b0, a};
    wire [8:0] y1_t1 = {1'b0, b};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] y1_t2 = y1_t0 - y1_t1;
    /* verilator lint_on UNUSEDSIGNAL */
    wire q_t0 = d_u == 8'd0;
    wire [8:0] q_t1 = {{1{c_u[7]}}, c_u};
    wire [8:0] q_t2 = {{1{d_u[7]}}, d_u};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] q = q_t0 ? 9'd0 : $unsigned($signed(q_t1) / $signed(q_t2));
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] r_t0 = $unsigned($signed(q_t1) % $signed(q_t2));
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] r = q_t0 ? 8'd0 : r_t0[7:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [15:0] y4_t0 = {a, b} >> n;
    /* verilator lint_on UNUSEDSIGNAL */
    assign y0 = y0_t0 ? (a + b) >> n : (a - b) << n;
    assign y1 = {1'b0, {8'd0, y1_t0 + y1_t1} * {9'd0, y1_t2[7:0]}} + {1'b0, {9'd0, a}};
    assign y2 = $signed($unsigned($signed(q[7:0] + r) >>> n));
    assign y3 = (y0_t0 != (a < b)) | (($signed(d_u) <= $signed(c_u)) & (a <= b));
    assign y4 = y4_t0[11:4] ^ ({b[7:4], a[3:0]} + ({a[n], 7'd0} | b >> 1));
    assign y5 = $signed({{8{c_u[7]}}, c_u} * 16'd3 - {{8{d_u[7]}}, d_u});
    assign y6 = (w + v) ^ w >> n ^ ((v << n) - 70'h2aaaaaaaaaaaaaaaaa);
    assign y7 = (w < v) == a[0] ? w[69:62] + a : ~b + 8'd1;
    assign y8 = $signed($unsigned($signed(c_u) >>> n) + (d_u << n));
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
