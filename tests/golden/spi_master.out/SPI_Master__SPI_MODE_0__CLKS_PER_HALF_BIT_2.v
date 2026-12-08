`timescale 1ns / 1ns
module SPI_Master__SPI_MODE_0__CLKS_PER_HALF_BIT_2 (
    /* verilator lint_off SYNCASYNCNET */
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
    wire ready_t0 = edges_left != 5'd0;
    wire at_leading = tick == 2'd1;
    wire at_trailing = tick == 2'd3;
    wire edges_left_t0 = at_leading | at_trailing;
    wire [4:0] edges_left_t1 = edges_left_t0 ? edges_left - 5'd1 : edges_left;
    wire [4:0] edges_left_t2 = ready_t0 ? edges_left_t1 : edges_left;
    wire [4:0] edges_left_t3 = i_TX_DV ? 5'h10 : edges_left_t2;
    wire spi_clk_t0 = i_TX_DV ? spi_clk : ready_t0 ? (edges_left_t0 ? ~spi_clk : spi_clk) : spi_clk;
    wire mosi_t0 = tx_dv & 1'b1;
    wire shift_edge = trailing;
    wire sample_edge = leading;
    wire [7:0] rx_byte_t0 = (rx_byte & ~(8'd1 << rx_bit)) | {7'd0, i_SPI_MISO} << rx_bit;
    wire [7:0] rx_byte_t1 = sample_edge ? rx_byte_t0 : rx_byte;
    wire [7:0] rx_byte_t2 = ready ? rx_byte : rx_byte_t1;
    always @(posedge i_Clk or negedge i_Rst_L) begin
        if (!i_Rst_L) begin
            ready <= 1'b0;
            edges_left <= 5'd0;
            tick <= 2'd0;
            spi_clk <= 1'b0;
            leading <= 1'b0;
            trailing <= 1'b0;
            tx_dv <= 1'b0;
            tx_byte <= 8'd0;
            mosi <= 1'b0;
            tx_bit <= 3'd7;
            rx_dv <= 1'b0;
            rx_byte <= 8'd0;
            rx_bit <= 3'd7;
            spi_clk_out <= 1'b0;
        end else begin
            ready <= i_TX_DV ? 1'b0 : ready_t0 ? 1'b0 : 1'b1;
            edges_left <= edges_left_t3;
            tick <= i_TX_DV ? tick : ready_t0 ? tick + 2'd1 : tick;
            spi_clk <= spi_clk_t0;
            leading <= i_TX_DV ? 1'b0 : ready_t0 ? at_leading : 1'b0;
            trailing <= i_TX_DV ? 1'b0 : ready_t0 ? at_trailing : 1'b0;
            tx_dv <= i_TX_DV;
            tx_byte <= i_TX_DV ? i_TX_Byte : tx_byte;
            mosi <= ready ? mosi : mosi_t0 ? tx_byte[7] : shift_edge ? tx_byte[tx_bit] : mosi;
            tx_bit <= ready ? 3'd7 : mosi_t0 ? 3'd6 : shift_edge ? tx_bit - 3'd1 : tx_bit;
            rx_dv <= ready ? 1'b0 : sample_edge ? rx_bit == 3'd0 : 1'b0;
            rx_byte <= rx_byte_t2;
            rx_bit <= ready ? 3'd7 : sample_edge ? rx_bit - 3'd1 : rx_bit;
            spi_clk_out <= spi_clk;
        end
    end
    assign o_TX_Ready = ready;
    assign o_RX_DV = rx_dv;
    assign o_RX_Byte = rx_byte;
    assign o_SPI_Clk = spi_clk_out;
    assign o_SPI_MOSI = mosi;
    /* verilator lint_on SYNCASYNCNET */
endmodule
