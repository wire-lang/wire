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
    wire _t44 = _t42 == 2'd1;
    wire _t48 = _t44 ? 1'd1 : 1'd0;
    wire _t4 = _t48;
    wire [1:0] _t50 = state[5:4];
    wire _t52 = _t50 == 2'd1;
    wire [3:0] _t49 = state[3:0];
    wire [3:0] _t55 = _t52 ? _t49 : 4'd0;
    wire [3:0] _t5 = _t55;
    wire _t67 = code == 2'd0;
    wire _t63 = code == 2'd1;
    wire _t59 = code == 2'd2;
    wire [1:0] _t60 = _t59 ? 2'd2 : {2{1'bx}};
    wire [1:0] _t64 = _t63 ? 2'd1 : _t60;
    wire [1:0] _t68 = _t67 ? 2'd0 : _t64;
    wire [1:0] _t8 = _t68;
    wire _t70 = _t8 == 2'd0;
    wire [7:0] _t71 = a + b;
    wire _t73 = _t8 == 2'd1;
    wire [7:0] _t74 = a - b;
    wire [7:0] _t76 = a << 1'd1;
    wire [7:0] _t77 = _t73 ? _t74 : _t76;
    wire [7:0] _t78 = _t70 ? _t71 : _t77;
    wire [7:0] _t6 = _t78;
    wire _t80 = a == 8'd0;
    wire _t83 = 8'd1 <= a;
    wire _t85 = a <= 8'd15;
    wire _t86 = _t83 & _t85;
    wire [7:0] _t89 = a & 8'd128;
    wire _t91 = _t89 == 8'd128;
    wire [1:0] _t94 = _t91 ? 2'd3 : 2'd2;
    wire [1:0] _t95 = _t86 ? 2'd1 : _t94;
    wire [1:0] _t96 = _t80 ? 2'd0 : _t95;
    wire [1:0] _t7 = _t96;
    wire [1:0] _t10 = state[5:4];
    wire _t12 = _t10 == 2'd0;
    wire [5:0] _t15 = {2'd1, 4'd3};
    wire [5:0] _t16 = start ? _t15 : state;
    wire [1:0] _t17 = state[5:4];
    wire _t19 = _t17 == 2'd1;
    wire [3:0] _t20 = state[3:0];
    wire _t22 = _t20 == 4'd0;
    wire _t23 = _t19 & _t22;
    wire [5:0] _t26 = {2'd2, 4'd0};
    wire [3:0] _t27 = state[3:0];
    wire [1:0] _t28 = state[5:4];
    wire _t30 = _t28 == 2'd1;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t31 = state[3:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t33 = _t27 - 4'd1;
    wire [5:0] _t35 = {2'd1, _t33};
    wire [5:0] _t38 = {2'd0, 4'd0};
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
