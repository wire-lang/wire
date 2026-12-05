`timescale 1ns / 1ns
module CicDecimator__WIDTH_16__RMAX_2__M_1__N_2__REG_WIDTH_18 (
    input wire clk,
    input wire rst,
    input wire signed [15:0] input_tdata,
    input wire input_tvalid,
    input wire [1:0] rate,
    input wire output_tready,
    output wire input_tready,
    output wire signed [17:0] output_tdata,
    output wire output_tvalid
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [1:0] cycle;
    initial cycle = 2'd0;
    reg [35:0] sums;
    initial sums = 36'd0;
    reg [35:0] lines;
    initial lines = 36'd0;
    reg [35:0] diffs;
    initial diffs = 36'd0;
    wire [15:0] _t0 = $unsigned(input_tdata);
    wire [1:0] _t11 = 2'd0;
    wire _t12 = cycle != _t11;
    wire _t13 = output_tready | _t12;
    wire _t4 = _t13;
    wire [17:0] _t68 = diffs[35:18];
    wire [17:0] _t5 = _t68;
    wire [1:0] _t14 = 2'd0;
    wire _t15 = cycle == _t14;
    wire _t16 = input_tvalid & _t15;
    wire _t6 = _t16;
    wire _t17 = input_tvalid & _t4;
    wire take = _t17;
    wire [1:0] _t19 = 2'd1;
    wire _t20 = cycle < _t19;
    wire [1:0] _t21 = 2'd0;
    wire _t22 = rate == _t21;
    wire [1:0] _t23 = 2'd1;
    wire [2:0] _t24 = {1'd0, cycle};
    wire [2:0] _t25 = {1'd0, _t23};
    wire [2:0] _t26 = _t24 + _t25;
    wire [2:0] _t27 = {1'd0, rate};
    wire _t28 = _t26 < _t27;
    wire _t29 = _t22 | _t28;
    wire _t30 = _t20 & _t29;
    wire more = _t30;
    wire [1:0] _t32 = 2'd1;
    wire [1:0] _t33 = cycle + _t32;
    wire [1:0] _t34 = 2'd0;
    wire [1:0] _t35 = more ? _t33 : _t34;
    wire [1:0] _t36 = take ? _t35 : cycle;
    wire [17:0] _t37 = sums[17:0];
    wire [17:0] _t38 = {{2{_t0[15]}}, _t0};
    wire [17:0] _t39 = _t37 + _t38;
    wire [17:0] _t40 = sums[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] _t41 = {_t40, _t39};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [17:0] _t42 = sums[35:18];
    wire [17:0] _t43 = sums[17:0];
    wire [17:0] _t44 = _t42 + _t43;
    wire [17:0] _t45 = _t41[17:0];
    wire [35:0] _t46 = {_t44, _t45};
    wire [35:0] _t47 = take ? _t46 : sums;
    wire _t48 = _t6 & output_tready;
    wire give = _t48;
    wire [17:0] _t50 = sums[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [17:0] _t51 = lines[17:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [17:0] _t52 = lines[35:18];
    wire [35:0] _t53 = {_t52, _t50};
    wire [17:0] _t54 = lines[17:0];
    wire [17:0] _t55 = _t50 - _t54;
    wire [17:0] _t56 = diffs[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] _t57 = {_t56, _t55};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [17:0] _t58 = diffs[17:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [17:0] _t59 = _t53[35:18];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [17:0] _t60 = _t53[17:0];
    wire [35:0] _t61 = {_t58, _t60};
    wire [17:0] _t62 = lines[35:18];
    wire [17:0] _t63 = _t58 - _t62;
    wire [17:0] _t64 = _t57[17:0];
    wire [35:0] _t65 = {_t63, _t64};
    wire [35:0] _t66 = give ? _t61 : lines;
    wire [35:0] _t67 = give ? _t65 : diffs;
    always @(posedge clk) begin
        if (rst) begin
            cycle <= 2'd0;
            sums <= 36'd0;
            lines <= 36'd0;
            diffs <= 36'd0;
        end else begin
            cycle <= _t36;
            sums <= _t47;
            lines <= _t66;
            diffs <= _t67;
        end
    end
    assign input_tready = _t4;
    assign output_tdata = $signed(_t5);
    assign output_tvalid = _t6;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
