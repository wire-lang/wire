`timescale 1ns / 1ns
module GrayCount__W_4__S_Sys__D_Pix (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg [3:0] code;
    initial code = 4'd0;
    reg [3:0] first;
    initial first = 4'd0;
    reg [3:0] second;
    initial second = 4'd0;
    wire [1:0] _t39 = 2'd3;
    wire [3:0] _t40 = second >> _t39;
    wire _t41 = ^_t40;
    wire [2:0] _t23 = second[3:1];
    wire _t20 = 1'd0;
    wire [3:0] _t21 = second >> _t20;
    wire _t22 = ^_t21;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t24 = {_t23, _t22};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [1:0] _t30 = _t24[3:2];
    wire _t25 = 1'd1;
    wire [3:0] _t26 = second >> _t25;
    wire _t27 = ^_t26;
    wire _t28 = _t24[0];
    wire [1:0] _t29 = {_t27, _t28};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t31 = {_t30, _t29};
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t37 = _t31[3];
    wire [1:0] _t32 = 2'd2;
    wire [3:0] _t33 = second >> _t32;
    wire _t34 = ^_t33;
    wire [1:0] _t35 = _t31[1:0];
    wire [2:0] _t36 = {_t34, _t35};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t38 = {_t37, _t36};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [2:0] _t42 = _t38[2:0];
    wire [3:0] _t43 = {_t41, _t42};
    wire [3:0] _t1 = _t43;
    wire [3:0] _t5 = x;
    wire [3:0] _t6;
    wire [3:0] _t7 = x;
    wire _t8;
    wire [3:0] _t9 = 4'd1;
    wire [3:0] _t10 = _t6 + _t9;
    wire _t11 = x == _t10;
    wire _t12 = _t8 | _t11;
    wire [3:0] _t13 = 4'd1;
    wire [3:0] _t14 = _t6 - _t13;
    wire _t15 = x == _t14;
    wire _t16 = _t12 | _t15;
    wire _t17 = 1'd1;
    wire [3:0] _t18 = x >> _t17;
    wire [3:0] _t19 = x ^ _t18;
    always @(posedge clk) begin
        if (rst) begin
            code <= 4'd0;
        end else begin
            code <= _t19;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            first <= 4'd0;
            second <= 4'd0;
        end else begin
            first <= code;
            second <= first;
        end
    end
    past__N_1__T_u4__D_Sys \before (.clk(clk), .rst(rst), .x(_t5), .y(_t6));
    stable__T_u4__D_Sys _i1 (.clk(clk), .rst(rst), .x(_t7), .y(_t8));
`ifndef SYNTHESIS
    always @(posedge clk) begin
        if (!(rst)) begin
            if (!_t16) $error("the count changes by more than one between edges");
        end
    end
`endif
    assign y = _t1;
endmodule
