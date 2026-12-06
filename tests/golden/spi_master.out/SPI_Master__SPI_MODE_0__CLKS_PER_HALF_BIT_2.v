`timescale 1ns / 1ns
module SPI_Master__SPI_MODE_0__CLKS_PER_HALF_BIT_2 (
    input wire i_Clk,
    input wire i_Rst_L,
    input wire [7:0] i_TX_Byte,
    input wire i_TX_DV,
    input wire i_SPI_MISO,
    output wire o_TX_Ready,
    output wire o_RX_DV,
    output wire [7:0] o_RX_Byte,
    output wire o_SPI_Clk,
    output wire o_SPI_MOSI
);
    /* verilator lint_off SYNCASYNCNET */
    reg ready;
    reg [4:0] edges_left;
    reg [1:0] tick;
    reg spi_clk;
    reg leading;
    reg trailing;
    reg tx_dv;
    reg [7:0] tx_byte;
    reg mosi;
    reg [2:0] tx_bit;
    reg rx_dv;
    reg [7:0] rx_byte;
    reg [2:0] rx_bit;
    reg spi_clk_out;
    wire _t3 = ready;
    wire _t4 = rx_dv;
    wire [7:0] _t5 = rx_byte;
    wire _t6 = spi_clk_out;
    wire _t7 = mosi;
    wire _t27 = edges_left != 5'd0;
    wire [1:0] _t30 = tick + 2'd1;
    wire _t32 = tick == 2'd1;
    wire at_leading = _t32;
    wire _t35 = tick == 2'd3;
    wire at_trailing = _t35;
    wire _t37 = at_leading | at_trailing;
    wire [4:0] _t39 = edges_left - 5'd1;
    wire _t40 = ~spi_clk;
    wire [4:0] _t41 = _t37 ? _t39 : edges_left;
    wire _t42 = _t37 ? _t40 : spi_clk;
    wire _t44 = _t27 ? at_leading : 1'd0;
    wire _t45 = _t27 ? at_trailing : 1'd0;
    wire _t46 = _t27 ? 1'd0 : 1'd1;
    wire [4:0] _t47 = _t27 ? _t41 : edges_left;
    wire [1:0] _t48 = _t27 ? _t30 : tick;
    wire _t49 = _t27 ? _t42 : spi_clk;
    wire _t50 = i_TX_DV ? 1'd0 : _t44;
    wire _t51 = i_TX_DV ? 1'd0 : _t45;
    wire _t52 = i_TX_DV ? 1'd0 : _t46;
    wire [4:0] _t53 = i_TX_DV ? 5'd16 : _t47;
    wire [1:0] _t54 = i_TX_DV ? tick : _t48;
    wire _t55 = i_TX_DV ? spi_clk : _t49;
    wire [7:0] _t56 = i_TX_DV ? i_TX_Byte : tx_byte;
    wire _t59 = tx_dv & 1'd1;
    wire _t60 = tx_byte[7];
    wire shift_edge = trailing;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [7:0] _t63 = tx_byte >> tx_bit;
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t64 = _t63[0];
    wire [2:0] _t66 = tx_bit - 3'd1;
    wire [2:0] _t67 = shift_edge ? _t66 : tx_bit;
    wire _t68 = shift_edge ? _t64 : mosi;
    wire [2:0] _t69 = _t59 ? 3'd6 : _t67;
    wire _t70 = _t59 ? _t60 : _t68;
    wire [2:0] _t71 = ready ? 3'd7 : _t69;
    wire _t72 = ready ? mosi : _t70;
    wire sample_edge = leading;
    wire [7:0] _t77 = 8'd1 << rx_bit;
    wire [7:0] _t78 = ~_t77;
    wire [7:0] _t79 = rx_byte & _t78;
    wire [7:0] _t80 = {7'd0, i_SPI_MISO};
    wire [7:0] _t81 = _t80 << rx_bit;
    wire [7:0] _t82 = _t79 | _t81;
    wire [2:0] _t84 = rx_bit - 3'd1;
    wire _t86 = rx_bit == 3'd0;
    wire _t87 = sample_edge ? _t86 : 1'd0;
    wire [2:0] _t88 = sample_edge ? _t84 : rx_bit;
    wire [7:0] _t89 = sample_edge ? _t82 : rx_byte;
    wire _t90 = ready ? 1'd0 : _t87;
    wire [2:0] _t91 = ready ? 3'd7 : _t88;
    wire [7:0] _t92 = ready ? rx_byte : _t89;
    always @(posedge i_Clk or negedge i_Rst_L) begin
        if (!i_Rst_L) begin
            ready <= 1'd0;
            edges_left <= 5'd0;
            tick <= 2'd0;
            spi_clk <= 1'd0;
            leading <= 1'd0;
            trailing <= 1'd0;
            tx_dv <= 1'd0;
            tx_byte <= 8'd0;
            mosi <= 1'd0;
            tx_bit <= 3'd7;
            rx_dv <= 1'd0;
            rx_byte <= 8'd0;
            rx_bit <= 3'd7;
            spi_clk_out <= 1'd0;
        end else begin
            ready <= _t52;
            edges_left <= _t53;
            tick <= _t54;
            spi_clk <= _t55;
            leading <= _t50;
            trailing <= _t51;
            tx_dv <= i_TX_DV;
            tx_byte <= _t56;
            mosi <= _t72;
            tx_bit <= _t71;
            rx_dv <= _t90;
            rx_byte <= _t92;
            rx_bit <= _t91;
            spi_clk_out <= spi_clk;
        end
    end
    assign o_TX_Ready = _t3;
    assign o_RX_DV = _t4;
    assign o_RX_Byte = _t5;
    assign o_SPI_Clk = _t6;
    assign o_SPI_MOSI = _t7;
    /* verilator lint_on SYNCASYNCNET */
endmodule
