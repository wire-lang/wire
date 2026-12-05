`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire start,
    input wire [1:0] code,
    input wire [7:0] a,
    input wire [7:0] b,
    output wire busy,
    output wire [3:0] left,
    output wire [7:0] result,
    output wire [1:0] kind,
    output wire [1:0] op
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [5:0] state;
    initial state = 6'd0;
    wire [1:0] _t42 = state[5:4];
    wire [1:0] _t43 = 2'd1;
    wire _t44 = _t42 == _t43;
    wire _t46 = 1'd1;
    wire _t47 = 1'd0;
    wire _t48 = _t44 ? _t46 : _t47;
    wire _t4 = _t48;
    wire [1:0] _t50 = state[5:4];
    wire [1:0] _t51 = 2'd1;
    wire _t52 = _t50 == _t51;
    wire [3:0] _t49 = state[3:0];
    wire [3:0] _t54 = 4'd0;
    wire [3:0] _t55 = _t52 ? _t49 : _t54;
    wire [3:0] _t5 = _t55;
    wire [1:0] _t66 = 2'd0;
    wire _t67 = code == _t66;
    wire [1:0] _t65 = 2'd0;
    wire [1:0] _t62 = 2'd1;
    wire _t63 = code == _t62;
    wire [1:0] _t61 = 2'd1;
    wire [1:0] _t58 = 2'd2;
    wire _t59 = code == _t58;
    wire [1:0] _t57 = 2'd2;
    wire [1:0] _t56 = {2{1'bx}};
    wire [1:0] _t60 = _t59 ? _t57 : _t56;
    wire [1:0] _t64 = _t63 ? _t61 : _t60;
    wire [1:0] _t68 = _t67 ? _t65 : _t64;
    wire [1:0] _t8 = _t68;
    wire [1:0] _t69 = 2'd0;
    wire _t70 = _t8 == _t69;
    wire [7:0] _t71 = a + b;
    wire [1:0] _t72 = 2'd1;
    wire _t73 = _t8 == _t72;
    wire [7:0] _t74 = a - b;
    wire _t75 = 1'd1;
    wire [7:0] _t76 = a << _t75;
    wire [7:0] _t77 = _t73 ? _t74 : _t76;
    wire [7:0] _t78 = _t70 ? _t71 : _t77;
    wire [7:0] _t6 = _t78;
    wire [7:0] _t79 = 8'd0;
    wire _t80 = a == _t79;
    wire [1:0] _t81 = 2'd0;
    wire [7:0] _t82 = 8'd1;
    wire _t83 = _t82 <= a;
    wire [7:0] _t84 = 8'd15;
    wire _t85 = a <= _t84;
    wire _t86 = _t83 & _t85;
    wire [1:0] _t87 = 2'd1;
    wire [7:0] _t88 = 8'd128;
    wire [7:0] _t89 = a & _t88;
    wire [7:0] _t90 = 8'd128;
    wire _t91 = _t89 == _t90;
    wire [1:0] _t92 = 2'd3;
    wire [1:0] _t93 = 2'd2;
    wire [1:0] _t94 = _t91 ? _t92 : _t93;
    wire [1:0] _t95 = _t86 ? _t87 : _t94;
    wire [1:0] _t96 = _t80 ? _t81 : _t95;
    wire [1:0] _t7 = _t96;
    wire [1:0] _t10 = state[5:4];
    wire [1:0] _t11 = 2'd0;
    wire _t12 = _t10 == _t11;
    wire [3:0] _t13 = 4'd3;
    wire [1:0] _t14 = 2'd1;
    wire [5:0] _t15 = {_t14, _t13};
    wire [5:0] _t16 = start ? _t15 : state;
    wire [1:0] _t17 = state[5:4];
    wire [1:0] _t18 = 2'd1;
    wire _t19 = _t17 == _t18;
    wire [3:0] _t20 = state[3:0];
    wire [3:0] _t21 = 4'd0;
    wire _t22 = _t20 == _t21;
    wire _t23 = _t19 & _t22;
    wire [1:0] _t24 = 2'd2;
    wire [3:0] _t25 = 4'd0;
    wire [5:0] _t26 = {_t24, _t25};
    wire [3:0] _t27 = state[3:0];
    wire [1:0] _t28 = state[5:4];
    wire [1:0] _t29 = 2'd1;
    wire _t30 = _t28 == _t29;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t31 = state[3:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t32 = 4'd1;
    wire [3:0] _t33 = _t27 - _t32;
    wire [1:0] _t34 = 2'd1;
    wire [5:0] _t35 = {_t34, _t33};
    wire [1:0] _t36 = 2'd0;
    wire [3:0] _t37 = 4'd0;
    wire [5:0] _t38 = {_t36, _t37};
    wire [5:0] _t39 = _t30 ? _t35 : _t38;
    wire [5:0] _t40 = _t23 ? _t26 : _t39;
    wire [5:0] _t41 = _t12 ? _t16 : _t40;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t45 = state[3:0];
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t53 = state[3:0];
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge clk) begin
        if (rst) begin
            state <= 6'd0;
        end else begin
            state <= _t41;
        end
    end
    assign busy = _t4;
    assign left = _t5;
    assign result = _t6;
    assign kind = _t7;
    assign op = _t8;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
