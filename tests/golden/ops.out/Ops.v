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
    wire [7:0] _t61 = a + b;
    wire [7:0] _t62 = _t61 >> n;
    wire [7:0] _t63 = a - b;
    wire [7:0] _t64 = _t63 << n;
    wire [7:0] _t65 = _t60 ? _t62 : _t64;
    wire [7:0] _t7 = _t65;
    wire [8:0] _t16 = {1'd0, a};
    wire [8:0] _t17 = {1'd0, b};
    wire [8:0] _t18 = _t16 + _t17;
    wire [16:0] _t23 = {8'd0, _t18};
    wire [8:0] _t19 = {1'd0, a};
    wire [8:0] _t20 = {1'd0, b};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t21 = _t19 - _t20;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t22 = _t21[7:0];
    wire [16:0] _t24 = {9'd0, _t22};
    wire [16:0] _t25 = _t23 * _t24;
    wire [17:0] _t27 = {1'd0, _t25};
    wire [16:0] _t26 = {9'd0, a};
    wire [17:0] _t28 = {1'd0, _t26};
    wire [17:0] _t29 = _t27 + _t28;
    wire [17:0] _t8 = _t29;
    wire [7:0] _t31 = 8'd0;
    wire _t32 = _t3 == _t31;
    wire [8:0] _t33 = 9'd0;
    wire [8:0] _t34 = {{1{_t2[7]}}, _t2};
    wire [8:0] _t35 = {{1{_t3[7]}}, _t3};
    wire [8:0] _t36 = $unsigned($signed(_t34) / $signed(_t35));
    wire [8:0] _t37 = _t32 ? _t33 : _t36;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] q = _t37;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t38 = q[7:0];
    wire [7:0] _t40 = 8'd0;
    wire _t41 = _t3 == _t40;
    wire [7:0] _t42 = 8'd0;
    wire [8:0] _t43 = {{1{_t2[7]}}, _t2};
    wire [8:0] _t44 = {{1{_t3[7]}}, _t3};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t45 = $unsigned($signed(_t43) % $signed(_t44));
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t46 = _t45[7:0];
    wire [7:0] _t47 = _t41 ? _t42 : _t46;
    wire [7:0] r = _t47;
    wire [7:0] _t48 = _t38 + r;
    wire [7:0] _t49 = $unsigned($signed(_t48) >>> n);
    wire [7:0] _t9 = _t49;
    wire _t53 = $signed(_t2) < $signed(_t3);
    wire _t54 = a < b;
    wire _t55 = _t53 != _t54;
    wire _t56 = $signed(_t3) <= $signed(_t2);
    wire _t57 = a <= b;
    wire _t58 = _t56 & _t57;
    wire _t59 = _t55 | _t58;
    wire _t10 = _t59;
    wire [15:0] _t66 = {a, b};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [15:0] _t67 = _t66 >> n;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t68 = _t67[11:4];
    wire [3:0] _t69 = b[7:4];
    wire [3:0] _t70 = a[3:0];
    wire [7:0] _t71 = {_t69, _t70};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [7:0] _t72 = a >> n;
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t73 = _t72[0];
    wire [6:0] _t74 = 7'd0;
    wire [7:0] _t75 = {_t73, _t74};
    wire _t76 = 1'd1;
    wire [7:0] _t77 = b >> _t76;
    wire [7:0] _t78 = _t75 | _t77;
    wire [7:0] _t79 = _t71 + _t78;
    wire [7:0] _t80 = _t68 ^ _t79;
    wire [7:0] _t11 = _t80;
    wire [15:0] _t81 = {{8{_t2[7]}}, _t2};
    wire [15:0] _t82 = 16'd3;
    wire [15:0] _t83 = _t81 * _t82;
    wire [15:0] _t84 = {{8{_t3[7]}}, _t3};
    wire [15:0] _t85 = _t83 - _t84;
    wire [15:0] _t12 = _t85;
    wire [69:0] _t86 = w + v;
    wire [69:0] _t87 = w >> n;
    wire [69:0] _t88 = _t86 ^ _t87;
    wire [69:0] _t89 = v << n;
    wire [69:0] _t90 = 70'd787061080478274202282;
    wire [69:0] _t91 = _t89 - _t90;
    wire [69:0] _t92 = _t88 ^ _t91;
    wire [69:0] _t13 = _t92;
    wire _t93 = w < v;
    wire _t94 = a[0];
    wire _t95 = _t93 == _t94;
    wire [7:0] _t96 = w[69:62];
    wire [7:0] _t97 = _t96 + a;
    wire [7:0] _t98 = ~b;
    wire [7:0] _t99 = 8'd1;
    wire [7:0] _t100 = _t98 + _t99;
    wire [7:0] _t101 = _t95 ? _t97 : _t100;
    wire [7:0] _t14 = _t101;
    wire [7:0] _t50 = $unsigned($signed(_t2) >>> n);
    wire [7:0] _t51 = _t3 << n;
    wire [7:0] _t52 = _t50 + _t51;
    wire [7:0] _t15 = _t52;
    assign y0 = _t7;
    assign y1 = _t8;
    assign y2 = $signed(_t9);
    assign y3 = _t10;
    assign y4 = _t11;
    assign y5 = $signed(_t12);
    assign y6 = _t13;
    assign y7 = _t14;
    assign y8 = $signed(_t15);
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
